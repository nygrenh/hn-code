//! Blocking blob operations behind [`FileBlobStore`](crate::FileBlobStore).
use crate::prelude::*;

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use blobs::{BlobDigest, BlobEntry, BlobInfo, GcReport, GcRequest, PutExpect, parse_blob_digest};

use crate::{
    fsops::{
        create_new_file, ensure_private_dir, hash_copy, io_error, modified_at, real_dir,
        regular_file_len, remove_file_if_present, sync_dir, touch,
    },
    layout::shard_name,
    shared::Shared,
    upload,
};

/// Temporaries younger than this are never collected, whatever the grace.
const MIN_STALE_TEMPORARY_MS: i64 = 10 * 60 * 1000;

fn create_temp(shared: &Shared) -> Result<(PathBuf, File), Error> {
    let directory = shared.layout.tmp_dir();
    for _attempt in 0..64 {
        let path = directory.join(format!(
            "tmp-{}-{}",
            std::process::id(),
            shared.next_suffix()
        ));
        match create_new_file(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_error(error)),
        }
    }
    Err(blobs_fs_err!(
        Io,
        "unable to allocate a temporary blob file"
    ))
}

/// Durable publish: copy+hash into a temp file, fsync, link, fsync the shard.
pub(crate) fn put_file(
    shared: &Shared,
    source: &Path,
    expect: PutExpect,
) -> Result<BlobInfo, Error> {
    put_file_with_reserved(shared, source, expect, 0)
}

/// Publishes a file while treating `reserved` bytes as quota already held by
/// its caller, such as an upload being converted into a blob.
pub(crate) fn put_file_with_reserved(
    shared: &Shared,
    source: &Path,
    expect: PutExpect,
    reserved: u64,
) -> Result<BlobInfo, Error> {
    let metadata = match fs::symlink_metadata(source) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(blobs_fs_err!(NotFound, "source file not found"));
        }
        Err(error) => return Err(io_error(error)),
    };
    if !metadata.file_type().is_file() {
        return Err(blobs_fs_err!(
            InvalidRequest,
            "source is not a regular file"
        ));
    }
    let cap = expect.max_size().min(shared.limits.max_blob_bytes());
    if metadata.len() > cap {
        return Err(blobs_fs_err!(TooLarge, "content exceeds size limit"));
    }
    ensure_private_dir(&shared.layout.sha256_dir())?;
    ensure_private_dir(&shared.layout.tmp_dir())?;
    let (temporary, temporary_file) = create_temp(shared)?;
    let result = stage_and_link(
        shared,
        source,
        expect,
        cap,
        reserved,
        &temporary,
        temporary_file,
    );
    // On success the blob is already durable; a leftover temp is collected later.
    let cleanup =
        remove_file_if_present(&temporary).and_then(|_removed| sync_dir(&shared.layout.tmp_dir()));
    match result {
        Ok(info) => Ok(info),
        Err(error) => {
            drop(cleanup);
            Err(error)
        }
    }
}

fn stage_and_link(
    shared: &Shared,
    source: &Path,
    expect: PutExpect,
    cap: u64,
    reserved: u64,
    temporary: &Path,
    mut temporary_file: File,
) -> Result<BlobInfo, Error> {
    let mut input = File::open(source).map_err(io_error)?;
    let (digest, size) = hash_copy(&mut input, Some(&mut temporary_file), cap)?;
    if expect.size().is_some_and(|expected| expected != size) {
        return Err(blobs_fs_err!(SizeMismatch, "content size does not match"));
    }
    if expect.digest().is_some_and(|expected| expected != digest) {
        return Err(blobs_fs_err!(
            DigestMismatch,
            "content digest does not match"
        ));
    }
    let _in_flight = shared.mark_inflight(digest)?;
    let destination = shared.layout.blob_path(digest);
    let shard = shared.layout.shard_dir(digest);
    ensure_private_dir(&shard)?;
    if regular_file_len(&destination)?.is_some() {
        return refresh_existing(&destination, digest, size);
    }
    let mut quota = shared.lock_quota()?;
    let used = list(shared)?
        .iter()
        .fold(0_u64, |sum, entry| sum.saturating_add(entry.info().size()));
    let additional = size.saturating_sub(reserved);
    if used
        .saturating_add(quota.reserved)
        .saturating_add(additional)
        > shared.limits.max_session_bytes()
    {
        return Err(blobs_fs_err!(QuotaExceeded, "session blob quota exceeded"));
    }
    quota.reserved = quota.reserved.saturating_add(additional);
    let result = (|| {
        temporary_file.sync_all().map_err(io_error)?;
        drop(temporary_file);
        match fs::hard_link(temporary, &destination) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                return refresh_existing(&destination, digest, size);
            }
            Err(error) => return Err(io_error(error)),
        }
        sync_dir(&shard)?;
        Ok(BlobInfo::new(digest, size))
    })();
    quota.reserved = quota.reserved.saturating_sub(additional);
    result
}

/// An identical blob already exists: verify it and restart its GC grace.
fn refresh_existing(path: &Path, digest: BlobDigest, size: u64) -> Result<BlobInfo, Error> {
    let mut file = File::open(path).map_err(io_error)?;
    match hash_copy(&mut file, None, size) {
        Ok((found, length)) if found == digest && length == size => {}
        Ok(_) => {
            return Err(blobs_fs_err!(
                Corrupt,
                "stored blob does not match its digest"
            ));
        }
        Err(error) if error.kind() == ErrorKind::TooLarge => {
            return Err(blobs_fs_err!(
                Corrupt,
                "stored blob does not match its digest"
            ));
        }
        Err(error) => return Err(error),
    }
    touch(path)?;
    Ok(BlobInfo::new(digest, size))
}

pub(crate) fn open_range(
    shared: &Shared,
    digest: BlobDigest,
    size: u64,
    offset: u64,
    len: usize,
) -> Result<blobs::BlobRange, Error> {
    if len > shared.limits.max_chunk_bytes() {
        return Err(blobs_fs_err!(TooLarge, "read length exceeds chunk limit"));
    }
    if !real_dir(&shared.layout.sha256_dir())? || !real_dir(&shared.layout.shard_dir(digest))? {
        return Err(blobs_fs_err!(NotFound, "blob not found"));
    }
    if offset > size {
        return Err(blobs_fs_err!(InvalidRequest, "read offset is past the end"));
    }
    let path = shared.layout.blob_path(digest);
    let Some(stored) = regular_file_len(&path)? else {
        return Err(blobs_fs_err!(NotFound, "blob not found"));
    };
    if stored != size {
        return Err(blobs_fs_err!(Corrupt, "stored blob size does not match"));
    }
    let wanted = usize::try_from(size - offset).map_or(len, |remaining| remaining.min(len));
    let mut file = File::open(&path).map_err(io_error)?;
    file.seek(SeekFrom::Start(offset)).map_err(io_error)?;
    let mut bytes = vec![0_u8; wanted];
    file.read_exact(&mut bytes).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            blobs_fs_err!(Corrupt, "stored blob is truncated", error,)
        } else {
            io_error(error)
        }
    })?;
    Ok(blobs::BlobRange::new(bytes, size))
}

pub(crate) fn exists(shared: &Shared, digest: BlobDigest) -> Result<bool, Error> {
    if !real_dir(&shared.layout.sha256_dir())? || !real_dir(&shared.layout.shard_dir(digest))? {
        return Ok(false);
    }
    Ok(regular_file_len(&shared.layout.blob_path(digest))?.is_some())
}

pub(crate) fn delete(shared: &Shared, digest: BlobDigest) -> Result<bool, Error> {
    if !real_dir(&shared.layout.sha256_dir())? || !real_dir(&shared.layout.shard_dir(digest))? {
        return Ok(false);
    }
    let removed = remove_file_if_present(&shared.layout.blob_path(digest))?;
    if removed {
        sync_dir(&shared.layout.shard_dir(digest))?;
    }
    Ok(removed)
}

/// Lists well-formed blob files; anything else under `blobs/sha256` is ignored.
pub(crate) fn list(shared: &Shared) -> Result<Vec<BlobEntry>, Error> {
    if !real_dir(&shared.layout.sha256_dir())? {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    for shard in read_dir_or_empty(&shared.layout.sha256_dir())? {
        let shard = shard.map_err(io_error)?;
        let shard_text = shard.file_name().to_string_lossy().into_owned();
        let is_dir = shard.file_type().is_ok_and(|kind| kind.is_dir());
        if !is_dir || shard_text.len() != 2 {
            continue;
        }
        for blob in read_dir_or_empty(&shard.path())? {
            let blob = blob.map_err(io_error)?;
            let name = blob.file_name().to_string_lossy().into_owned();
            let Ok(digest) = parse_blob_digest(&name) else {
                continue;
            };
            if shard_name(digest) != shard_text {
                continue;
            }
            let Ok(metadata) = fs::symlink_metadata(blob.path()) else {
                continue;
            };
            if metadata.file_type().is_file() {
                entries.push(BlobEntry::new(
                    BlobInfo::new(digest, metadata.len()),
                    modified_at(&metadata)?,
                ));
            }
        }
    }
    Ok(entries)
}

fn read_dir_or_empty(path: &Path) -> Result<Vec<io::Result<fs::DirEntry>>, Error> {
    match fs::read_dir(path) {
        Ok(entries) => Ok(entries.collect()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(io_error(error)),
    }
}

pub(crate) fn collect_garbage(shared: &Shared, request: &GcRequest) -> Result<GcReport, Error> {
    let _lifecycle = shared.lock_lifecycle()?;
    let staged: HashSet<BlobDigest> = upload::complete_targets(shared)?;
    let grace_ms = i64::try_from(request.grace().as_millis()).unwrap_or(i64::MAX);
    let cutoff = request.now().unix_millis().saturating_sub(grace_ms);
    let mut removed = Vec::new();
    let mut freed = 0_u64;
    for entry in list(shared)? {
        let digest = entry.info().digest();
        if request.referenced().contains(&digest)
            || staged.contains(&digest)
            || entry.modified().unix_millis() > cutoff
        {
            continue;
        }
        // Holding the lock across the delete stops a concurrent put from
        // refreshing and then losing the same blob.
        let in_flight = shared.lock_inflight()?;
        if in_flight.contains_key(&digest) {
            continue;
        }
        let path = shared.layout.blob_path(digest);
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.file_type().is_file() || modified_at(&metadata)?.unix_millis() > cutoff {
            continue;
        }
        if remove_file_if_present(&path)? {
            sync_dir(&shared.layout.shard_dir(digest))?;
            removed.push(digest);
            freed = freed.saturating_add(metadata.len());
        }
        drop(in_flight);
    }
    let temporaries = remove_stale_temporaries(shared, request.now().unix_millis(), grace_ms)?;
    Ok(GcReport::new(removed, freed, temporaries))
}

fn remove_stale_temporaries(shared: &Shared, now_ms: i64, grace_ms: i64) -> Result<usize, Error> {
    if !real_dir(&shared.layout.tmp_dir())? {
        return Ok(0);
    }
    let cutoff = now_ms.saturating_sub(grace_ms.max(MIN_STALE_TEMPORARY_MS));
    let mut count = 0;
    for entry in read_dir_or_empty(&shared.layout.tmp_dir())? {
        let entry = entry.map_err(io_error)?;
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if metadata.file_type().is_file()
            && modified_at(&metadata)?.unix_millis() <= cutoff
            && remove_file_if_present(&entry.path())?
        {
            count += 1;
        }
    }
    Ok(count)
}
