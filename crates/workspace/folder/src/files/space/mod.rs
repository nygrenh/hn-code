//! Free disk space.
use crate::prelude::*;

use std::path::Path;

/// Returns the bytes this process may still use on the filesystem of `path`, or `None` where
/// the platform offers no safe way to ask, as on Windows. Blocking.
///
/// # Errors
///
/// `Io` when the filesystem cannot be asked. No side effects.
#[cfg(unix)]
pub fn free_bytes(path: &Path) -> Result<Option<u64>, Error> {
    let filesystem = rustix::fs::statvfs(path)
        .map_err(|error| folder_err!(Io, "free disk space is unknown", error))?;
    Ok(Some(
        filesystem.f_bavail.saturating_mul(filesystem.f_frsize),
    ))
}

/// Returns the bytes this process may still use on the filesystem of `path`, or `None` where
/// the platform offers no safe way to ask, as on Windows. Blocking.
///
/// # Errors
///
/// `Io` when the filesystem cannot be asked. No side effects.
#[cfg(not(unix))]
pub fn free_bytes(_path: &Path) -> Result<Option<u64>, Error> {
    Ok(None)
}
