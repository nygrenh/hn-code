//! Absolute repository and worktree locations.
use crate::prelude::*;

use std::path::{Component, Path, PathBuf};

const MAX_PATH_BYTES: usize = 4096;
/// The worktree's directory name inside a session directory.
const WORKTREE_DIR: &str = "worktree";

/// A registered project repository: an absolute path with no `.` or `..`.
///
/// Construction does no I/O; the adapter verifies that it is a repository.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct RepositoryPath(PathBuf);

impl RepositoryPath {
    /// Validates a repository path.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] on `repository` for a relative,
    /// non-normalized or oversized path. No side effects.
    pub fn new(path: impl Into<PathBuf>) -> Result<Self, Error> {
        let path = path.into();
        if !normalized_absolute(&path) {
            return Err(worktree_err!(
                InvalidRequest {
                    field: "repository"
                },
                "repository path is not absolute and normalized"
            ));
        }
        Ok(Self(path))
    }

    /// Returns the path.
    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for RepositoryPath {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl TryFrom<PathBuf> for RepositoryPath {
    type Error = Error;

    fn try_from(value: PathBuf) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

/// A session worktree location: an absolute path with no `.` or `..`.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct WorktreePath(PathBuf);

impl WorktreePath {
    /// Validates a worktree path.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] on `worktree` for a relative,
    /// non-normalized or oversized path. No side effects.
    pub fn new(path: impl Into<PathBuf>) -> Result<Self, Error> {
        let path = path.into();
        if !normalized_absolute(&path) || path.parent().is_none() {
            return Err(worktree_err!(
                InvalidRequest { field: "worktree" },
                "worktree path is not absolute and normalized"
            ));
        }
        Ok(Self(path))
    }

    /// Returns the session worktree location `<session_dir>/worktree`.
    ///
    /// # Errors
    ///
    /// As [`Self::new`] for the joined path.
    pub fn in_session_dir(session_dir: &Path) -> Result<Self, Error> {
        Self::new(session_dir.join(WORKTREE_DIR))
    }

    /// Returns the path.
    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for WorktreePath {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl TryFrom<PathBuf> for WorktreePath {
    type Error = Error;

    fn try_from(value: PathBuf) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

fn normalized_absolute(path: &Path) -> bool {
    path.is_absolute()
        && path.as_os_str().len() <= MAX_PATH_BYTES
        && path.components().all(|part| {
            matches!(
                part,
                Component::Prefix(_) | Component::RootDir | Component::Normal(_)
            )
        })
        // `components` hides interior `.` and trailing `/`; the rebuilt path exposes them.
        && path.components().collect::<PathBuf>().as_os_str() == path.as_os_str()
}
