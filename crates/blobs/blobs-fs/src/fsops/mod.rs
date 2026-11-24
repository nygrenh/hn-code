//! Synchronous filesystem primitives. Callers run them on the blocking pool.
use crate::prelude::*;

use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    time::UNIX_EPOCH,
};

use blobs::BlobDigest;
use time_base::Timestamp;

const COPY_BUFFER: usize = 64 * 1024;

pub(crate) fn io_error(error: io::Error) -> Error {
    blobs_fs_err!(Io, "blob filesystem operation failed", error,)
}

/// Confirms that `path` is a real directory. Missing directories are
/// reported as `false`; symlinks and other entries are rejected.
pub(crate) fn real_dir(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => Ok(true),
        Ok(_) => Err(blobs_fs_err!(InvalidRoot, "path is not a directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(io_error(error)),
    }
}

/// Creates `path` and any missing parents with mode 0700, syncing each new
/// entry's parent. An existing component must be a real directory.
pub(crate) fn ensure_private_dir(path: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => Ok(()),
        Ok(_) => Err(blobs_fs_err!(InvalidRoot, "path is not a directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let parent = path
                .parent()
                .ok_or_else(|| blobs_fs_err!(InvalidRoot, "directory has no parent"))?;
            ensure_private_dir(parent)?;
            match private_dir_builder().create(path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(io_error(error)),
            }
            sync_dir(parent)
        }
        Err(error) => Err(io_error(error)),
    }
}

#[cfg(unix)]
fn private_dir_builder() -> fs::DirBuilder {
    let mut builder = fs::DirBuilder::new();
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
}

/// Off unix the directory inherits the parent's ACL.
#[cfg(not(unix))]
fn private_dir_builder() -> fs::DirBuilder {
    fs::DirBuilder::new()
}

#[cfg(unix)]
pub(crate) fn sync_dir(path: &Path) -> Result<(), Error> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(io_error)
}

#[cfg(not(unix))]
pub(crate) fn sync_dir(_path: &Path) -> Result<(), Error> {
    // No portable directory fsync outside Unix.
    Ok(())
}

/// Creates a new file that must not exist, mode 0600.
pub(crate) fn create_new_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// Returns the length of the regular file at `path`, or `None` when absent.
/// A symlink or other non-regular entry is corrupt.
pub(crate) fn regular_file_len(path: &Path) -> Result<Option<u64>, Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() => Ok(Some(metadata.len())),
        Ok(_) => Err(blobs_fs_err!(Corrupt, "stored entry is not a regular file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(error)),
    }
}

/// Removes a file; a missing file is success. Returns whether it existed.
pub(crate) fn remove_file_if_present(path: &Path) -> Result<bool, Error> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(io_error(error)),
    }
}

/// Sets a file's modification time to now.
pub(crate) fn touch(path: &Path) -> Result<(), Error> {
    OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(std::time::SystemTime::now()))
        .map_err(io_error)
}

/// Converts a file's modification time to a [`Timestamp`], clamping
/// pre-epoch or out-of-range times to the epoch.
pub(crate) fn modified_at(metadata: &Metadata) -> Result<Timestamp, Error> {
    let millis = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .unwrap_or_default();
    Timestamp::from_unix_millis(millis)
        .map_err(|error| blobs_fs_err!(Internal, "file time is out of range", error,))
}

/// Streams `source` to `sink` (when given) while hashing, failing with
/// `TooLarge` once more than `cap` bytes were read.
pub(crate) fn hash_copy(
    source: &mut File,
    mut sink: Option<&mut File>,
    cap: u64,
) -> Result<(BlobDigest, u64), Error> {
    let mut hasher = BlobDigest::hasher();
    let mut buffer = vec![0_u8; COPY_BUFFER];
    let mut total = 0_u64;
    loop {
        let read = match source.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(io_error(error)),
        };
        let chunk = buffer
            .get(..read)
            .ok_or_else(|| blobs_fs_err!(Internal, "read length exceeds buffer"))?;
        total = total.saturating_add(read as u64);
        if total > cap {
            return Err(blobs_fs_err!(TooLarge, "content exceeds size limit"));
        }
        hasher.update(chunk);
        if let Some(sink) = sink.as_deref_mut() {
            sink.write_all(chunk).map_err(io_error)?;
        }
    }
    Ok((hasher.finalize(), total))
}
