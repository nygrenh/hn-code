//! Which data directory `tau master` acts on.
use crate::prelude::*;

use std::ffi::OsString;
use std::path::PathBuf;

use crate::config::Settings;

/// `explicit` (flag or `TAU_DATA_DIR`), else the master's own default, else the
/// directory `tau setup` uses when the default does not exist yet.
///
/// # Errors
///
/// [`ErrorKind::Config`] when no directory can be derived.
pub(super) fn resolve(settings: &Settings, explicit: Option<PathBuf>) -> Result<PathBuf, Error> {
    let setup_dir = settings.dir().join("master");
    let path = pick(explicit, &|name| std::env::var_os(name), setup_dir).ok_or_else(|| {
        cli_err!(
            Config,
            "no data directory: pass --data-dir or set TAU_DATA_DIR"
        )
    })?;
    std::path::absolute(path)
        .map_err(|error| cli_err!(Config, "data directory path is invalid", error))
}

fn pick(
    explicit: Option<PathBuf>,
    env: &dyn Fn(&str) -> Option<OsString>,
    setup_dir: PathBuf,
) -> Option<PathBuf> {
    let explicit = explicit.filter(|path| !path.as_os_str().is_empty());
    if explicit.is_some() {
        return explicit;
    }
    let default = default_master_dir(env);
    match default {
        Some(dir) if dir.exists() || !setup_dir.exists() => Some(dir),
        _ => Some(setup_dir),
    }
}

/// Mirrors the master's default: `$XDG_DATA_HOME/tau/master`, else
/// `~/.local/share/tau/master`; on Windows `%LOCALAPPDATA%\tau\master` first.
fn default_master_dir(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let from = |name: &str| {
        env(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let local = if cfg!(windows) {
        from("LOCALAPPDATA").map(|dir| dir.join("tau").join("master"))
    } else {
        None
    };
    local
        .or_else(|| from("XDG_DATA_HOME").map(|dir| dir.join("tau").join("master")))
        .or_else(|| from("HOME").map(|home| home.join(".local/share/tau/master")))
}
