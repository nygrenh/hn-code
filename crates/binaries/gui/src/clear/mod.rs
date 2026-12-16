//! `--clear`: move the local master data and client config directories to `<dir>.old`.
use crate::prelude::*;

use std::ffi::OsStr;
use std::fs::{self, OpenOptions, TryLockError};
use std::io::ErrorKind as IoKind;
use std::path::{Component, Path, PathBuf};

use process_base::{LocalMaster, StopOutcome};

/// Which hn-code files a directory may hold.
#[derive(Clone, Copy, Debug)]
struct Layout {
    /// One of these must be present in a non-empty directory.
    markers: &'static [&'static str],
    /// Everything else hn-code creates there.
    others: &'static [&'static str],
}

const MASTER: Layout = Layout {
    markers: &["master.db", "master.toml", "master.lock"],
    others: &[
        "master.db-wal",
        "master.db-shm",
        "master.db-journal",
        "master.toml.tmp",
        "master.addr",
        "stop.request",
        "admin.sock",
        "keys",
        "sessions",
        "tmp",
        "trash",
        "quarantine",
        "logs",
        ".DS_Store",
    ],
};

const CLIENT: Layout = Layout {
    markers: &[
        "client.db",
        "client.db.lock",
        "gui-state.json",
        "gui-logo.json",
    ],
    others: &[
        "client.db-wal",
        "client.db-shm",
        "client.db-journal",
        "keys",
        "logs",
        ".DS_Store",
    ],
};

/// Leftover of an interrupted `gui-state.json` save.
const STATE_TEMP_PREFIX: &str = ".hn-code-gui-state.";

/// A directory to move, already checked.
struct Target {
    dir: PathBuf,
    backup: PathBuf,
}

/// Stops the master of `data` and moves `data` and `config` aside, replacing older backups.
/// Missing and empty directories are left alone. Reports each step through `say`. Blocking.
///
/// # Errors
///
/// [`ErrorKind::LocalState`] when a directory or backup is unsafe to move, the master
/// cannot be stopped, or a filesystem call fails; [`ErrorKind::LocalStore`] when a client
/// has the database open. Nothing is moved unless every check and the stop succeeded; a
/// failing move leaves earlier ones done, as reported.
pub(crate) fn clear(
    data: Option<&Path>,
    config: &Path,
    home: Option<&Path>,
    master: &LocalMaster,
    say: &mut dyn FnMut(String),
) -> Result<(), Error> {
    let config = absolute(config)?;
    let data = data.map(absolute).transpose()?;
    let mut dirs = Vec::new();
    match &data {
        Some(data) if *data == config => dirs.push((config.clone(), vec![MASTER, CLIENT])),
        Some(data) => {
            dirs.push((data.clone(), vec![MASTER]));
            dirs.push((config.clone(), vec![CLIENT]));
        }
        None => dirs.push((config.clone(), vec![CLIENT])),
    }
    let mut targets = Vec::new();
    for (dir, layouts) in &dirs {
        match check(dir, layouts, home)? {
            Found::Files => {
                let backup = backup_of(dir)?;
                check(&backup, layouts, home)?;
                targets.push(Target {
                    dir: dir.clone(),
                    backup,
                });
            }
            Found::Missing | Found::Empty => {
                say(format!("nothing to clear in {}", dir.display()));
            }
        }
    }
    check_apart(&targets)?;
    check_unused(&config)?;
    if let Some(data) = data.filter(|data| data.join("master.lock").exists()) {
        let outcome = master.stop(&data).map_err(|error| {
            let message = format!(
                "the master on {} could not be stopped, nothing was moved: {error}",
                data.display()
            );
            gui_err!(LocalState, message, error)
        })?;
        if matches!(outcome, StopOutcome::Stopped { .. }) {
            say(format!("stopped the master on {}", data.display()));
        }
    }
    for Target { dir, backup } in targets {
        if backup.exists() {
            fs::remove_dir_all(&backup).map_err(|error| io("cannot remove", &backup, error))?;
        }
        fs::rename(&dir, &backup).map_err(|error| io("cannot move", &dir, error))?;
        say(format!("moved {} to {}", dir.display(), backup.display()));
    }
    Ok(())
}

enum Found {
    Missing,
    Empty,
    Files,
}

/// Refuses anything that is not a plain directory of hn-code files.
fn check(dir: &Path, layouts: &[Layout], home: Option<&Path>) -> Result<Found, Error> {
    let refuse = |why: &str| {
        let message = format!("refusing to move {}: {why}", dir.display());
        Err(gui_err!(LocalState, message))
    };
    if dir.file_name().is_none() || dir.components().any(|part| part == Component::ParentDir) {
        return refuse("it is a filesystem root or contains `..`");
    }
    if home.is_some_and(|home| home.starts_with(dir)) {
        return refuse("it is or contains the home directory");
    }
    let metadata = match fs::symlink_metadata(dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == IoKind::NotFound => return Ok(Found::Missing),
        Err(error) => return Err(io("cannot inspect", dir, error)),
    };
    if !metadata.is_dir() {
        return refuse("it is a link or not a directory");
    }
    // A linked parent can lead back to the home directory.
    let real = fs::canonicalize(dir).map_err(|error| io("cannot inspect", dir, error))?;
    let real_home = home.and_then(|home| fs::canonicalize(home).ok());
    if real_home.is_some_and(|home| home.starts_with(&real)) {
        return refuse("it is or contains the home directory");
    }
    let mut found = Found::Empty;
    let mut marked = false;
    for entry in fs::read_dir(dir).map_err(|error| io("cannot read", dir, error))? {
        let name = entry
            .map_err(|error| io("cannot read", dir, error))?
            .file_name();
        let is_marker = layouts.iter().any(|l| listed(l.markers, &name));
        let known = is_marker
            || layouts.iter().any(|l| listed(l.others, &name))
            || name.to_string_lossy().starts_with(STATE_TEMP_PREFIX);
        if !known {
            return refuse(&format!(
                "it does not look like an hn-code directory, it holds {name:?}"
            ));
        }
        marked |= is_marker;
        found = Found::Files;
    }
    if matches!(found, Found::Files) && !marked {
        return refuse("it does not look like an hn-code directory");
    }
    Ok(found)
}

fn listed(names: &[&str], name: &OsStr) -> bool {
    names.iter().any(|known| name == *known)
}

fn absolute(dir: &Path) -> Result<PathBuf, Error> {
    std::path::absolute(dir).map_err(|error| io("invalid directory", dir, error))
}

/// `<dir>.old`.
fn backup_of(dir: &Path) -> Result<PathBuf, Error> {
    let mut name = dir
        .file_name()
        .ok_or_else(|| gui_err!(LocalState, "directory has no name"))?
        .to_os_string();
    name.push(".old");
    Ok(dir.with_file_name(name))
}

/// Refuses directories where one move or removal would take another with it.
fn check_apart(targets: &[Target]) -> Result<(), Error> {
    let paths: Vec<&PathBuf> = targets.iter().flat_map(|t| [&t.dir, &t.backup]).collect();
    for (index, path) in paths.iter().enumerate() {
        if paths
            .iter()
            .skip(index + 1)
            .any(|other| path.starts_with(other) || other.starts_with(path))
        {
            return Err(gui_err!(
                LocalState,
                "refusing to move: the data and config directories or their backups overlap"
            ));
        }
    }
    Ok(())
}

/// Refuses while a GUI or CLI holds the client database open.
fn check_unused(config: &Path) -> Result<(), Error> {
    let path = config.join("client.db.lock");
    let file = match OpenOptions::new().read(true).write(true).open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == IoKind::NotFound => return Ok(()),
        Err(error) => return Err(io("cannot open", &path, error)),
    };
    match file.try_lock() {
        Ok(()) => Ok(()),
        Err(TryLockError::WouldBlock) => Err(gui_err!(
            LocalStore,
            format!(
                "a client is using {}: close every hn-code client first",
                config.display()
            )
        )),
        Err(TryLockError::Error(error)) => Err(io("cannot lock", &path, error)),
    }
}

fn io(what: &str, path: &Path, error: std::io::Error) -> Error {
    let message = format!("{what} {}: {error}", path.display());
    gui_err!(LocalState, message, error)
}

#[cfg(all(test, unix))]
mod tests;
