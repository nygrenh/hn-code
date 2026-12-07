//! The default data directory of the local master.
use crate::prelude::*;

use std::{ffi::OsString, path::PathBuf};

/// The master's default data directory from the process environment.
///
/// `%LOCALAPPDATA%\hn-code\master` on Windows, else `$XDG_DATA_HOME/hn-code/master`, else
/// `~/.local/share/hn-code/master`. The path is made absolute; nothing is created.
///
/// # Errors
///
/// `Config` when the environment names no base directory or the path is invalid.
///
/// # Panics
///
/// Does not intentionally panic.
pub fn default_master_data_dir() -> Result<PathBuf, Error> {
    default_master_data_dir_from(&|name| std::env::var_os(name))
}

/// As [`default_master_data_dir`], reading variables through `env`.
///
/// # Errors
///
/// As [`default_master_data_dir`].
///
/// # Panics
///
/// Does not intentionally panic.
pub fn default_master_data_dir_from(
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<PathBuf, Error> {
    let from = |name: &str| {
        env(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let local = if cfg!(windows) {
        from("LOCALAPPDATA").map(|dir| dir.join("hn-code").join("master"))
    } else {
        None
    };
    let path = local
        .or_else(|| from("XDG_DATA_HOME").map(|dir| dir.join("hn-code").join("master")))
        .or_else(|| from("HOME").map(|home| home.join(".local/share/hn-code/master")))
        .ok_or_else(|| {
            process_err!(
                Config,
                "no data directory: set HN_CODE_DATA_DIR or --data-dir"
            )
        })?;
    std::path::absolute(&path)
        .map_err(|error| process_err!(Config, "data directory path is invalid", error))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &'static [(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    #[cfg(unix)]
    #[test]
    fn xdg_wins_over_home_and_empty_values_are_ignored() {
        let path = default_master_data_dir_from(&env(&[("XDG_DATA_HOME", "/x"), ("HOME", "/h")]));
        assert_eq!(path.unwrap(), std::path::Path::new("/x/hn-code/master"));
        let path = default_master_data_dir_from(&env(&[("XDG_DATA_HOME", ""), ("HOME", "/h")]));
        assert_eq!(
            path.unwrap(),
            std::path::Path::new("/h/.local/share/hn-code/master")
        );
    }

    #[test]
    fn no_base_directory_is_a_config_error() {
        let error = default_master_data_dir_from(&env(&[])).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Config);
    }
}
