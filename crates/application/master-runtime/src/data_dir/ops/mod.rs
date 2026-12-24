//! Blocking directory operations for create and reconcile; callers use the blocking pool.
use crate::prelude::*;

use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    str::FromStr,
};

use id_base::SessionId;

const CREATE_PREFIX: &str = "create-";

/// An entry of `sessions/`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SessionDirName {
    /// The directory name.
    pub(crate) name: String,
    /// The session, when the name is a canonical session id.
    pub(crate) session_id: Option<SessionId>,
}

/// Lists `sessions/`; only canonical lowercase hyphenated ids parse.
pub(crate) fn list_session_dirs(sessions: &Path) -> Result<Vec<SessionDirName>, Error> {
    let mut found = Vec::new();
    for entry in read_dir(sessions)? {
        let entry = entry.map_err(|source| Error::io(source, "sessions directory unreadable"))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let session_id = SessionId::from_str(&name)
            .ok()
            .filter(|id| id.to_string() == name);
        found.push(SessionDirName { name, session_id });
    }
    Ok(found)
}

/// Lists `tmp/create-<id>` directories with a canonical id.
pub(crate) fn list_create_dirs(tmp: &Path) -> Result<Vec<(SessionId, PathBuf)>, Error> {
    let mut found = Vec::new();
    for entry in read_dir(tmp)? {
        let entry = entry.map_err(|source| Error::io(source, "tmp directory unreadable"))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Some(id) = name.strip_prefix(CREATE_PREFIX) else {
            continue;
        };
        if let Some(session_id) = SessionId::from_str(id)
            .ok()
            .filter(|parsed| parsed.to_string() == id)
        {
            found.push((session_id, entry.path()));
        }
    }
    Ok(found)
}

/// Removes a directory tree, also one with folders that are closed to writing; a missing
/// one is not an error.
pub(crate) fn remove_tree(path: &Path) -> Result<(), Error> {
    let removed = match fs::remove_dir_all(path) {
        // Commands leave such folders in scratch, module caches for example.
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            open_folders(path).and_then(|()| fs::remove_dir_all(path))
        }
        removed => removed,
    };
    match removed {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(Error::io(error, "directory not removed"))
        }
        _ => Ok(()),
    }
}

/// Lets the owner list and change every folder of the tree, following no links.
#[cfg(unix)]
fn open_folders(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let mut folders = vec![path.to_path_buf()];
    while let Some(folder) = folders.pop() {
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                folders.push(entry.path());
            }
        }
    }
    Ok(())
}

/// Folder permissions do not stop a removal here.
#[cfg(not(unix))]
#[expect(clippy::unnecessary_wraps, reason = "the unix version can fail")]
fn open_folders(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// Renames `from` to `to` and fsyncs both parent directories.
pub(crate) fn rename_synced(from: &Path, to: &Path) -> Result<(), Error> {
    sync_dir(from)?;
    fs::rename(from, to).map_err(|source| Error::io(source, "directory not renamed"))?;
    for parent in [from.parent(), to.parent()].into_iter().flatten() {
        sync_dir(parent)?;
    }
    Ok(())
}

fn sync_dir(path: &Path) -> Result<(), Error> {
    File::open(path)
        .and_then(|dir| dir.sync_all())
        .map_err(|source| Error::io(source, "directory not synced"))
}

fn read_dir(path: &Path) -> Result<fs::ReadDir, Error> {
    fs::read_dir(path).map_err(|source| Error::io(source, "directory unreadable"))
}
