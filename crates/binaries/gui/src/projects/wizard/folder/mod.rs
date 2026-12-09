//! Checks of a repository folder: its shape anywhere, its content when the
//! master runs on this computer.
use crate::prelude::*;

use std::path::Path;

/// The last part of `path`, for a default project name.
pub(crate) fn basename(path: &str) -> String {
    path.trim()
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// Whether `path` is written as an absolute path on Unix or Windows.
fn absolute(path: &str) -> bool {
    let drive = matches!(
        path.as_bytes(),
        [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic()
    );
    path.starts_with('/') || path.starts_with("\\\\") || drive
}

/// Why `path` cannot be a repository folder by its shape alone.
pub(crate) fn shape(path: &str) -> Result<(), String> {
    let path = path.trim();
    if path.is_empty() {
        return Err("Enter the folder of your repository".into());
    }
    if !absolute(path) {
        return Err(
            "Use the full path, starting at the root, for example /home/you/project".into(),
        );
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CheckError {
    Missing,
    Access,
    Read,
    NotDirectory,
    NotRepository,
    TaskStopped,
}

impl CheckError {
    pub(crate) const fn text(self) -> &'static str {
        match self {
            Self::Missing => "That folder does not exist on this computer",
            Self::Access => "hn-code is not allowed to open that folder",
            Self::Read => "That folder could not be read",
            Self::NotDirectory => "That path is a file, not a folder",
            Self::NotRepository => "That folder is not a Git repository. Run git init in it first",
            Self::TaskStopped => "The folder could not be checked",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Issue {
    Local(CheckError),
    Request(crate::wizard::PhaseFailure),
}

impl Issue {
    pub(crate) fn text(&self) -> String {
        match self {
            Self::Local(error) => error.text().into(),
            Self::Request(failure) => failure.text(),
        }
    }
}

/// Whether the folder exists and holds a Git repository on this computer.
///
/// Blocks on the filesystem; run it off the UI thread.
pub(crate) fn inspect(path: &str) -> Result<(), CheckError> {
    let path = Path::new(path.trim());
    let meta = std::fs::metadata(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => CheckError::Missing,
        std::io::ErrorKind::PermissionDenied => CheckError::Access,
        _ => CheckError::Read,
    })?;
    if !meta.is_dir() {
        return Err(CheckError::NotDirectory);
    }
    // A worktree has a `.git` file, a clone a directory.
    if std::fs::symlink_metadata(path.join(".git")).is_err() {
        return Err(CheckError::NotRepository);
    }
    Ok(())
}

/// The host of an endpoint such as `wss://host:7000`.
fn host(endpoint: &str) -> &str {
    let rest = endpoint
        .split_once("://")
        .map_or(endpoint, |(_, rest)| rest);
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => authority
            .rsplit_once(':')
            .map_or(authority, |(host, _)| host),
    }
}

/// Whether every endpoint of a master points at this computer.
pub(crate) fn is_local(endpoints: &[String]) -> bool {
    !endpoints.is_empty()
        && endpoints.iter().all(|endpoint| {
            let host = host(endpoint);
            host == "localhost" || host == "::1" || host.starts_with("127.")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_and_names() {
        assert!(shape("").is_err() && shape("rel/x").is_err());
        assert!(shape("/a/b").is_ok() && shape("C:\\a").is_ok());
        assert_eq!(basename("/home/me/repo/"), "repo");
    }

    #[test]
    fn local_hosts() {
        assert!(is_local(&[
            "wss://127.0.0.1:7000".into(),
            "wss://[::1]:1".into()
        ]));
        assert!(!is_local(&["wss://host:7000".into()]) && !is_local(&[]));
    }

    #[test]
    fn inspect_refuses_missing_files_and_plain_folders() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().to_str().unwrap();
        assert!(inspect(plain).unwrap_err() == CheckError::NotRepository);
        assert!(inspect(&format!("{plain}/nope")).unwrap_err() == CheckError::Missing);
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        inspect(plain).unwrap();
    }
}
