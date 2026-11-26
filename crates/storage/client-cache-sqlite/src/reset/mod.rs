//! Explicit removal of a client database without opening SQLite.
use crate::prelude::*;

use std::io::ErrorKind as IoKind;
use std::path::{Component, Path, PathBuf};

use crate::lock::DbLock;

pub(crate) fn reset(path: &Path) -> Result<(), Error> {
    if path.file_name().is_none() {
        return Err(unsafe_path());
    }
    if !check_parents(path)? {
        return Ok(());
    }
    let lock_path = sibling(path, ".lock");
    check_file(&lock_path)?;
    let lock = DbLock::open(&lock_path)?;
    if !lock.try_exclusive()? {
        return Err(client_cache_err!(
            Busy,
            "client database is held by another process"
        ));
    }
    let files = [
        path.to_path_buf(),
        sibling(path, "-wal"),
        sibling(path, "-shm"),
    ];
    // Reject every unsafe target before removing anything.
    for file in &files {
        check_file(file)?;
    }
    for file in &files {
        match std::fs::remove_file(file) {
            Ok(()) => {}
            Err(error) if error.kind() == IoKind::NotFound => {}
            Err(error) => {
                return Err(client_cache_err!(
                    Io,
                    "cannot remove the client database file",
                    error
                ));
            }
        }
    }
    Ok(())
}

/// Reject symlink ancestors, including dangling links, before opening the lock.
fn check_parents(path: &Path) -> Result<bool, Error> {
    let mut current = PathBuf::new();
    let components: Vec<_> = path.components().collect();
    if components
        .iter()
        .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(unsafe_path());
    }
    for part in components.iter().take(components.len().saturating_sub(1)) {
        current.push(part.as_os_str());
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => return Err(unsafe_path()),
            Err(error) if error.kind() == IoKind::NotFound => return Ok(false),
            Err(error) => return Err(inspect_failed(error)),
        }
    }
    Ok(true)
}

fn check_file(path: &Path) -> Result<(), Error> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(unsafe_path()),
        Err(error) if error.kind() == IoKind::NotFound => Ok(()),
        Err(error) => Err(inspect_failed(error)),
    }
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn unsafe_path() -> Error {
    client_cache_err!(
        Invalid { field: "path" },
        "client database reset requires regular files without symlink traversal"
    )
}

fn inspect_failed(error: std::io::Error) -> Error {
    client_cache_err!(Io, "cannot inspect the client database path", error)
}
