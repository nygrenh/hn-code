//! Bounded local file reads and atomic state replacement.
use crate::prelude::*;

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use super::codec::{parse, render};
use super::{Loaded, MAX_STATE_BYTES, StateWarning, UiState};

/// Loads the state at `path`; never fails, see the module docs.
///
/// Blocks on file I/O; call it before the event loop starts.
pub(crate) fn load(path: &Path) -> Loaded {
    match read(path) {
        Ok(Some(bytes)) => parse(&bytes),
        Ok(None) => Loaded::default(),
        Err(error) => Loaded {
            state: UiState::default(),
            warnings: vec![StateWarning::Read(std::sync::Arc::new(error))],
        },
    }
}

/// The file's bytes, `None` when it does not exist.
fn read(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(gui_err!(
                LocalState,
                "ui state file could not be opened",
                error
            ));
        }
    };
    let mut bytes = Vec::new();
    file.take(MAX_STATE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| gui_err!(LocalState, "ui state file could not be read", error))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_STATE_BYTES {
        return Err(gui_err!(
            LocalState,
            "ui state file is too large; using defaults"
        ));
    }
    Ok(Some(bytes))
}

/// Writes `state` to `path` through a temporary file and a rename.
/// This blocks on filesystem I/O. Callers must keep it off async executor workers.
///
/// # Errors
/// [`ErrorKind::LocalState`] when rendering is oversized, or as [`replace`].
pub(crate) fn save(path: &Path, state: &UiState) -> Result<(), Error> {
    replace(path, &render(state)?)
}

/// Atomically replaces the file at `path` with `bytes`. Blocking.
///
/// # Errors
/// [`ErrorKind::LocalState`] when the directory or temporary file cannot be
/// created, the temporary contents cannot be flushed, temporary cleanup fails,
/// or replacement fails. Before rename, errors leave the existing file intact
/// and remove the temporary file when possible.
pub(crate) fn replace(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|error| gui_err!(LocalState, "ui state directory could not be created", error))?;
    let (temporary_path, mut file) = create_temporary(parent).map_err(|error| {
        gui_err!(
            LocalState,
            "ui state temporary file could not be created",
            error
        )
    })?;
    let mut temporary = TemporaryFile::new(temporary_path.clone());
    if let Err(error) = file.write_all(bytes) {
        drop(file);
        return Err(temporary.failure("ui state file could not be written", error));
    }
    if let Err(error) = file.sync_all() {
        drop(file);
        return Err(temporary.failure("ui state file could not be flushed", error));
    }
    drop(file);
    if let Err(error) = std::fs::rename(&temporary_path, path) {
        return Err(temporary.failure("ui state file could not be replaced", error));
    }
    Ok(())
}

fn create_temporary(parent: &Path) -> std::io::Result<(PathBuf, std::fs::File)> {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    for attempt in 0..32_u8 {
        let temporary_name = format!(
            ".hn-code-gui-state.{}.{nonce}.{attempt}.tmp",
            std::process::id()
        );
        let temporary_path = parent.join(temporary_name);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&temporary_path) {
            Ok(file) => return Ok((temporary_path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::other(
        "no unique ui state temporary file name was available",
    ))
}

struct TemporaryFile {
    path: PathBuf,
}

impl TemporaryFile {
    fn new(path: PathBuf) -> Self {
        Self { path }
    }

    fn failure(&mut self, message: &'static str, primary: std::io::Error) -> Error {
        match self.cleanup() {
            Ok(()) => gui_err!(LocalState, message, primary),
            Err(cleanup) => gui_err!(
                LocalState,
                format!("{message}; temporary cleanup failed: {cleanup}"),
                primary
            ),
        }
    }

    fn cleanup(&mut self) -> std::io::Result<()> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}
