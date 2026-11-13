//! Blocking upload-staging operations.
use crate::prelude::*;

use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use blobs::{BeginUpload, BlobDigest, BlobInfo, PutExpect, UploadState, UploadStatus};
use id_base::{DeviceId, UploadId};
use time_base::Timestamp;

use super::meta::Meta;
use crate::{
    fsops::{
        create_new_file, ensure_private_dir, io_error, real_dir, regular_file_len,
        remove_file_if_present, sync_dir,
    },
    shared::Shared,
    store,
};

fn data_path(dir: &Path) -> PathBuf {
    dir.join("data")
}
fn meta_path(dir: &Path) -> PathBuf {
    dir.join("meta")
}

fn write_meta(dir: &Path, meta: &Meta, durable: bool) -> Result<(), Error> {
    let temporary = dir.join("meta.tmp");
    drop(remove_file_if_present(&temporary));
    let mut file = create_new_file(&temporary).map_err(io_error)?;
    file.write_all(&meta.encode()).map_err(io_error)?;
    if durable {
        file.sync_all().map_err(io_error)?;
    }
    drop(file);
    fs::rename(&temporary, meta_path(dir)).map_err(io_error)?;
    if durable {
        sync_dir(dir)?;
    }
    Ok(())
}

fn read_meta(shared: &Shared, id: UploadId) -> Result<Meta, Error> {
    if !real_dir(&shared.layout.uploads_dir())? {
        return Err(blobs_fs_err!(NotFound, "upload not found"));
    }
    let mut bytes = Vec::new();
    let directory = shared.layout.upload_dir(id);
    match fs::symlink_metadata(&directory) {
        Ok(metadata) if metadata.file_type().is_dir() => {}
        Ok(_) => {
            return Err(blobs_fs_err!(
                Corrupt,
                "upload directory is not a directory"
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(blobs_fs_err!(NotFound, "upload not found"));
        }
        Err(error) => return Err(io_error(error)),
    }
    let path = meta_path(&directory);
    if crate::fsops::regular_file_len(&path)?.is_none() {
        return Err(blobs_fs_err!(NotFound, "upload not found"));
    }
    match File::open(path) {
        Ok(mut file) => {
            // The record is fixed-size; reading one byte more exposes oversize files.
            (&mut file)
                .take(256)
                .read_to_end(&mut bytes)
                .map_err(io_error)?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(blobs_fs_err!(NotFound, "upload not found"));
        }
        Err(error) => return Err(io_error(error)),
    }
    Meta::decode(&bytes)
}

/// Loads an upload and hides other owners' uploads as not found.
fn owned_meta(shared: &Shared, owner: DeviceId, id: UploadId) -> Result<Meta, Error> {
    let meta = read_meta(shared, id)?;
    if meta.owner != owner {
        return Err(blobs_fs_err!(NotFound, "upload not found"));
    }
    Ok(meta)
}

fn received(shared: &Shared, id: UploadId, meta: &Meta) -> Result<u64, Error> {
    if meta.state == UploadState::Complete {
        return Ok(meta.size);
    }
    let length = regular_file_len(&data_path(&shared.layout.upload_dir(id)))?
        .ok_or_else(|| blobs_fs_err!(Corrupt, "upload data is missing"))?;
    if length > meta.size {
        return Err(blobs_fs_err!(Corrupt, "upload data exceeds declared size"));
    }
    Ok(length)
}

fn snapshot(shared: &Shared, id: UploadId, meta: &Meta) -> Result<UploadStatus, Error> {
    Ok(UploadStatus {
        upload_id: id,
        owner: meta.owner,
        key: meta.key,
        size: meta.size,
        digest: meta.digest,
        media_type: meta.media_type,
        received: received(shared, id, meta)?,
        state: meta.state,
        last_chunk_at: meta.last_chunk_at,
    })
}

type Scanned = (UploadId, Result<Meta, Error>);

/// Every well-named staging directory with its record or the reason it failed.
fn scan(shared: &Shared) -> Result<Vec<Scanned>, Error> {
    if !real_dir(&shared.layout.uploads_dir())? {
        return Ok(Vec::new());
    }
    let entries = match fs::read_dir(shared.layout.uploads_dir()) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(io_error(error)),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(io_error)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(id) = name.parse::<UploadId>() else {
            continue;
        };
        if id.to_string() != name || !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        found.push((id, read_meta(shared, id)));
    }
    Ok(found)
}

/// Digests of completed uploads; GC keeps them until adoption or expiry.
pub(crate) fn complete_targets(shared: &Shared) -> Result<HashSet<BlobDigest>, Error> {
    Ok(scan(shared)?
        .into_iter()
        .filter_map(|(_id, meta)| meta.ok())
        .filter(|meta| meta.state == UploadState::Complete)
        .map(|meta| meta.digest)
        .collect())
}

fn remove_staging(shared: &Shared, id: UploadId) -> Result<(), Error> {
    if !real_dir(&shared.layout.uploads_dir())? {
        return Ok(());
    }
    match fs::remove_dir_all(shared.layout.upload_dir(id)) {
        Ok(()) => sync_dir(&shared.layout.uploads_dir()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(error)),
    }
}

pub(crate) fn begin(shared: &Shared, request: BeginUpload) -> Result<UploadStatus, Error> {
    let _lifecycle = shared.lock_lifecycle()?;
    if request.size == 0 {
        return Err(blobs_fs_err!(
            InvalidRequest,
            "upload size must be positive"
        ));
    }
    if request.size > shared.limits.max_blob_bytes() {
        return Err(blobs_fs_err!(TooLarge, "upload exceeds size limit"));
    }
    let staged = scan(shared)?;
    let mut total = 0_usize;
    let mut owned = 0_usize;
    let mut staged_bytes = 0_u64;
    for (id, meta) in &staged {
        let Ok(meta) = meta else { continue };
        if meta.owner == request.owner && meta.key == request.key {
            if meta.size != request.size
                || meta.digest != request.digest
                || meta.media_type != request.media_type
            {
                return Err(blobs_fs_err!(
                    Conflict,
                    "upload key was used for other content"
                ));
            }
            return snapshot(shared, *id, meta);
        }
        if meta.state == UploadState::Receiving {
            total += 1;
            staged_bytes = staged_bytes.saturating_add(meta.size);
            if meta.owner == request.owner {
                owned += 1;
            }
        }
    }
    if total >= shared.limits.max_staged_uploads() || owned >= shared.limits.max_staged_per_owner()
    {
        return Err(blobs_fs_err!(Busy, "too many staged uploads"));
    }
    let mut quota = shared.lock_quota()?;
    let blob_bytes = store::ops::list(shared)?
        .iter()
        .fold(0_u64, |sum, entry| sum.saturating_add(entry.info().size()));
    let reserved_staged = quota.uploads.values().copied().sum::<u64>();
    let unreserved_staged = staged_bytes.saturating_sub(reserved_staged);
    if blob_bytes
        .saturating_add(quota.reserved)
        .saturating_add(unreserved_staged)
        .saturating_add(request.size)
        > shared.limits.max_session_bytes()
    {
        return Err(blobs_fs_err!(QuotaExceeded, "session blob quota exceeded"));
    }
    quota.reserved = quota.reserved.saturating_add(request.size);
    let uploads = shared.layout.uploads_dir();
    ensure_private_dir(&uploads)?;
    let dir = shared.layout.upload_dir(request.upload_id);
    match fs::DirBuilder::new().create(&dir) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            quota.reserved = quota.reserved.saturating_sub(request.size);
            return Err(blobs_fs_err!(Conflict, "upload id is already in use"));
        }
        Err(error) => {
            quota.reserved = quota.reserved.saturating_sub(request.size);
            return Err(io_error(error));
        }
    }
    let meta = Meta {
        owner: request.owner,
        key: request.key,
        size: request.size,
        digest: request.digest,
        media_type: request.media_type,
        created_at: request.now,
        last_chunk_at: request.now,
        state: UploadState::Receiving,
    };
    let created = (|| {
        create_new_file(&data_path(&dir))
            .map_err(io_error)?
            .sync_all()
            .map_err(io_error)?;
        write_meta(&dir, &meta, true)?;
        sync_dir(&uploads)
    })();
    if let Err(error) = created {
        drop(remove_staging(shared, request.upload_id));
        quota.reserved = quota.reserved.saturating_sub(request.size);
        return Err(error);
    }
    quota.uploads.insert(request.upload_id, request.size);
    snapshot(shared, request.upload_id, &meta)
}

pub(crate) fn chunk(
    shared: &Shared,
    owner: DeviceId,
    id: UploadId,
    offset: u64,
    data: &[u8],
    now: Timestamp,
) -> Result<UploadStatus, Error> {
    let _guard = shared.lock_upload(id)?;
    let mut meta = owned_meta(shared, owner, id)?;
    if meta.state == UploadState::Complete {
        return Err(blobs_fs_err!(Conflict, "upload is already finished"));
    }
    if data.is_empty() {
        return Err(blobs_fs_err!(InvalidRequest, "chunk is empty"));
    }
    if data.len() > shared.limits.max_chunk_bytes() {
        return Err(blobs_fs_err!(TooLarge, "chunk exceeds size limit"));
    }
    let length = data.len() as u64;
    let have = received(shared, id, &meta)?;
    let path = data_path(&shared.layout.upload_dir(id));
    if offset < have {
        // A resent chunk is acknowledged only when it repeats stored bytes.
        let end = offset.saturating_add(length);
        if end <= have && stored_equals(&path, offset, data)? {
            return snapshot(shared, id, &meta);
        }
        return Err(blobs_fs_err!(
            OffsetMismatch { received: have },
            "chunk offset is not the received length"
        ));
    }
    if offset != have {
        return Err(blobs_fs_err!(
            OffsetMismatch { received: have },
            "chunk offset is not the received length"
        ));
    }
    if have.saturating_add(length) > meta.size {
        return Err(blobs_fs_err!(
            TooLarge,
            "chunk exceeds declared upload size"
        ));
    }
    if crate::fsops::regular_file_len(&path)?.is_none() {
        return Err(blobs_fs_err!(Corrupt, "upload data is missing"));
    }
    OpenOptions::new()
        .append(true)
        .open(&path)
        .and_then(|mut file| file.write_all(data))
        .map_err(io_error)?;
    meta.last_chunk_at = now;
    write_meta(&shared.layout.upload_dir(id), &meta, false)?;
    snapshot(shared, id, &meta)
}

fn stored_equals(path: &Path, offset: u64, data: &[u8]) -> Result<bool, Error> {
    let mut file = File::open(path).map_err(io_error)?;
    file.seek(SeekFrom::Start(offset)).map_err(io_error)?;
    let mut stored = vec![0_u8; data.len()];
    file.read_exact(&mut stored).map_err(io_error)?;
    Ok(stored == data)
}

pub(crate) fn status(
    shared: &Shared,
    owner: DeviceId,
    id: UploadId,
) -> Result<UploadStatus, Error> {
    let meta = owned_meta(shared, owner, id)?;
    snapshot(shared, id, &meta)
}

pub(crate) fn finish(
    shared: &Shared,
    owner: DeviceId,
    id: UploadId,
    now: Timestamp,
) -> Result<BlobInfo, Error> {
    let _lifecycle = shared.lock_lifecycle()?;
    let _guard = shared.lock_upload(id)?;
    let mut meta = owned_meta(shared, owner, id)?;
    if meta.state == UploadState::Complete {
        if !store::ops::exists(shared, meta.digest)? {
            return Err(blobs_fs_err!(Corrupt, "completed upload blob is missing"));
        }
        return Ok(BlobInfo::new(meta.digest, meta.size));
    }
    let dir = shared.layout.upload_dir(id);
    let data = data_path(&dir);
    let have = match received(shared, id, &meta) {
        Ok(have) => have,
        Err(error) if error.kind() == ErrorKind::Corrupt => {
            remove_staging(shared, id)?;
            release_upload_reservation(shared, id)?;
            return Err(blobs_fs_err!(
                SizeMismatch,
                "upload data does not match its declared size",
                error,
            ));
        }
        Err(error) => return Err(error),
    };
    if have < meta.size {
        return Err(blobs_fs_err!(Incomplete, "upload is incomplete"));
    }
    if crate::fsops::regular_file_len(&data)?.is_none() {
        return Err(blobs_fs_err!(Corrupt, "upload data is missing"));
    }
    File::open(&data)
        .and_then(|file| file.sync_all())
        .map_err(io_error)?;
    let expect = PutExpect::up_to(meta.size)
        .with_digest(meta.digest)
        .with_size(meta.size);
    let reserved = shared
        .lock_quota()?
        .uploads
        .get(&id)
        .copied()
        .unwrap_or_default();
    let info = match store::ops::put_file_with_reserved(shared, &data, expect, reserved) {
        Ok(info) => info,
        Err(error) => {
            if matches!(
                error.kind(),
                ErrorKind::DigestMismatch | ErrorKind::SizeMismatch
            ) {
                remove_staging(shared, id)?;
                release_upload_reservation(shared, id)?;
            }
            return Err(error);
        }
    };
    meta.state = UploadState::Complete;
    meta.last_chunk_at = now;
    write_meta(&dir, &meta, true)?;
    // The blob now holds the bytes; free the staging copy.
    remove_file_if_present(&data)?;
    sync_dir(&dir)?;
    release_upload_reservation(shared, id)?;
    Ok(info)
}

pub(crate) fn abort(shared: &Shared, owner: DeviceId, id: UploadId) -> Result<(), Error> {
    let _lifecycle = shared.lock_lifecycle()?;
    let _guard = shared.lock_upload(id)?;
    match read_meta(shared, id) {
        Ok(meta) if meta.owner != owner => Err(blobs_fs_err!(NotFound, "upload not found")),
        Ok(_) => {
            remove_staging(shared, id)?;
            release_upload_reservation(shared, id)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            remove_staging(shared, id)?;
            release_upload_reservation(shared, id)
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn list(shared: &Shared) -> Result<Vec<UploadStatus>, Error> {
    let mut out = Vec::new();
    for (id, meta) in scan(shared)? {
        if let Ok(meta) = meta
            && let Ok(status) = snapshot(shared, id, &meta)
        {
            out.push(status);
        }
    }
    Ok(out)
}

pub(crate) fn expire(
    shared: &Shared,
    now: Timestamp,
    ttl: Duration,
) -> Result<Vec<UploadId>, Error> {
    let _lifecycle = shared.lock_lifecycle()?;
    let mut removed = Vec::new();
    for (id, meta) in scan(shared)? {
        if shared.is_upload_active(id)? {
            continue;
        }
        let stale = match &meta {
            Ok(meta) => meta
                .last_chunk_at
                .checked_add(ttl)
                .is_some_and(|deadline| deadline < now),
            Err(_) => true,
        };
        if stale {
            remove_staging(shared, id)?;
            release_upload_reservation(shared, id)?;
            removed.push(id);
        }
    }
    Ok(removed)
}

fn release_upload_reservation(shared: &Shared, id: UploadId) -> Result<(), Error> {
    let mut quota = shared.lock_quota()?;
    if let Some(size) = quota.uploads.remove(&id) {
        quota.reserved = quota.reserved.saturating_sub(size);
    }
    Ok(())
}
