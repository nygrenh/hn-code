//! Validated paths relative to a workspace root.
use crate::prelude::*;

use std::{
    ffi::OsStr,
    fmt, fs,
    path::{Component, Path, PathBuf},
};

const MAX_PATH_BYTES: usize = 4096;
const MAX_COMPONENTS: usize = 256;
/// Git metadata; tools never read or write it.
pub(crate) const GIT_DIR: &str = ".git";

/// The folder a path is relative to. Only a workspace keeps its `.git` out of reach.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Folder {
    Workspace,
    Scratch,
}

impl fmt::Display for Folder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Workspace => "workspace",
            Self::Scratch => "scratch folder",
        })
    }
}

/// Drops `.` components and refuses every path that could lead out of its root lexically.
pub(super) fn normalize(path: &Path, folder: Folder) -> Result<PathBuf, Error> {
    if path.as_os_str().len() > MAX_PATH_BYTES || path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(folder_err!(
            InvalidRequest { field: "path" },
            format!("{folder} path is invalid")
        ));
    }
    let mut normalized = PathBuf::new();
    let mut count = 0_usize;
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(name)
                if folder == Folder::Workspace && name == OsStr::new(GIT_DIR) =>
            {
                return Err(folder_err!(
                    PathEscape,
                    format!("{folder} path names git metadata")
                ));
            }
            Component::Normal(name) => {
                count += 1;
                normalized.push(name);
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(folder_err!(
                    PathEscape,
                    format!("{folder} path leaves the {folder}")
                ));
            }
        }
    }
    if count > MAX_COMPONENTS {
        return Err(folder_err!(
            InvalidRequest { field: "path" },
            format!("{folder} path is too deep")
        ));
    }
    Ok(normalized)
}

/// A normalized path relative to a workspace root.
///
/// `.` components are dropped. Absolute paths, `..`, NUL bytes and any `.git`
/// component are refused, so the path cannot name anything outside the root
/// lexically; symlinks are checked when it is resolved. The empty path is the
/// root itself.
#[derive(Clone, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct WorkspacePath(PathBuf);

impl WorkspacePath {
    /// Normalizes and validates `path`.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::PathEscape`] for an absolute path, a `..` or a `.git` component.
    /// - [`ErrorKind::InvalidRequest`] on `path` for NUL bytes or more than 4 KiB
    ///   or 256 components.
    ///
    /// No side effects.
    pub fn new(path: impl AsRef<Path>) -> Result<Self, Error> {
        normalize(path.as_ref(), Folder::Workspace).map(Self)
    }

    /// Returns the root path (empty).
    pub fn root() -> Self {
        Self::default()
    }

    /// Returns whether this is the root.
    pub fn is_root(&self) -> bool {
        self.0.as_os_str().is_empty()
    }

    /// Returns the relative path.
    pub fn as_path(&self) -> &Path {
        &self.0
    }

    /// Appends one directory entry name already known to be valid.
    pub(crate) fn child(&self, name: &OsStr) -> Self {
        Self(self.0.join(name))
    }
}

/// The path below `root` that `path` names; see [`super::WorkspaceHandle::locate`]. Blocking.
pub(super) fn locate(root: &Path, path: &Path) -> Result<WorkspacePath, Error> {
    if !path.is_absolute() || path.as_os_str().len() > MAX_PATH_BYTES {
        return WorkspacePath::new(path);
    }
    let root = fs::canonicalize(root).map_err(super::local::io_error)?;
    let ancestors: Vec<&Path> = path.ancestors().collect();
    // The outermost folder inside the root decides, so the rest is judged like a relative path.
    // Resolved folders compare by component, whatever links, drive or `\\?\` form name them.
    for ancestor in ancestors.into_iter().rev() {
        let Ok(real) = fs::canonicalize(ancestor) else {
            continue;
        };
        if let (Ok(inside), Ok(rest)) = (real.strip_prefix(&root), path.strip_prefix(ancestor)) {
            return WorkspacePath::new(inside.join(rest));
        }
    }
    Err(folder_err!(
        PathEscape,
        "absolute path is outside the project folder"
    ))
}

impl AsRef<Path> for WorkspacePath {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl TryFrom<&str> for WorkspacePath {
    type Error = Error;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<&Path> for WorkspacePath {
    type Error = Error;

    fn try_from(value: &Path) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl fmt::Debug for WorkspacePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("WorkspacePath")
            .field(&self.0)
            .finish()
    }
}

impl fmt::Display for WorkspacePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_root() {
            formatter.write_str(".")
        } else {
            write!(formatter, "{}", self.0.display())
        }
    }
}
