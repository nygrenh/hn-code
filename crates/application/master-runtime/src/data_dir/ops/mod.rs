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

/// Removes a directory tree; a missing one is not an error.
pub(crate) fn remove_tree(path: &Path) -> Result<(), Error> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(Error::io(error, "directory not removed"))
        }
        _ => Ok(()),
    }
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
