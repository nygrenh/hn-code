//! Where the GUI keeps its local state.
use crate::prelude::*;

use std::path::{Path, PathBuf};

/// UI state file inside the config directory.
const STATE_FILE: &str = "gui-state.json";
/// Also known to `--clear`.
const LOGO_FILE: &str = "gui-logo.json";

/// Deletes the client database before starting the window or opening device keys.
/// Blocks on filesystem calls; keys and UI state are preserved.
///
/// # Errors
///
/// [`ErrorKind::LocalState`] when no config directory can be resolved, or
/// [`ErrorKind::LocalStore`] when the database is in use or cannot be deleted.
/// A deletion failure may leave a partially removed database; retry the reset.
pub(crate) fn reset_db(explicit: Option<&Path>) -> Result<(), Error> {
    let dir = config_dir(explicit).ok_or_else(|| {
        gui_err!(
            LocalState,
            "no config directory: set HN_CODE_CONFIG_DIR or --config-dir"
        )
    })?;
    let path = dir.join("client.db");
    client_cache_sqlite::SqliteClientCache::reset(&path).map_err(|error| {
        gui_err!(
            LocalStore,
            format!("local database {} cannot be reset", path.display()),
            error
        )
    })
}

/// The client config directory: explicit, `HN_CODE_CONFIG_DIR`, then the platform default.
pub(crate) fn config_dir(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = explicit {
        return Some(dir.to_path_buf());
    }
    let from = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) = from("HN_CODE_CONFIG_DIR") {
        return Some(dir);
    }
    if cfg!(windows) {
        return from("APPDATA").map(|dir| dir.join("hn-code"));
    }
    from("XDG_CONFIG_HOME")
        .map(|dir| dir.join("hn-code"))
        .or_else(|| from("HOME").map(|home| home.join(".config").join("hn-code")))
}

/// The local master's data directory: `HN_CODE_DATA_DIR`, then the master's default.
pub(crate) fn data_dir() -> Option<PathBuf> {
    std::env::var_os("HN_CODE_DATA_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| process_base::default_master_data_dir().ok())
}

/// The logo's memory inside `dir`.
pub(crate) fn logo_path(dir: &Path) -> PathBuf {
    dir.join(LOGO_FILE)
}

/// The UI state file inside `dir`.
pub(crate) fn state_path(dir: &Path) -> PathBuf {
    dir.join(STATE_FILE)
}
