//! Absolute project folder locations.
use crate::prelude::*;

use std::path::{Component, Path, PathBuf};

const MAX_PATH_BYTES: usize = 4096;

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
            return Err(folder_err!(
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
