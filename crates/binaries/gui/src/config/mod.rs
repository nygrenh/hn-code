//! Where the GUI keeps its local state.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::path::{Path, PathBuf};

/// UI state file inside the config directory.
const STATE_FILE: &str = "gui-state.json";

/// The client config directory: explicit, `TAU_CONFIG_DIR`, then the platform default.
pub(crate) fn config_dir(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = explicit {
        return Some(dir.to_path_buf());
    }
    let from = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) = from("TAU_CONFIG_DIR") {
        return Some(dir);
    }
    if cfg!(windows) {
        return from("APPDATA").map(|dir| dir.join("tau"));
    }
    from("XDG_CONFIG_HOME")
        .map(|dir| dir.join("tau"))
        .or_else(|| from("HOME").map(|home| home.join(".config").join("tau")))
}

/// The UI state file inside `dir`.
pub(crate) fn state_path(dir: &Path) -> PathBuf {
    dir.join(STATE_FILE)
}
