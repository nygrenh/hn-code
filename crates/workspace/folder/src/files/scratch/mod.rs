//! Validated paths relative to a session's scratch folder.
use crate::prelude::*;

use std::{
    fmt,
    path::{Path, PathBuf},
};

use super::{
    confined::Confined,
    path::{Folder, normalize},
};

pub use folder::ScratchFolder;
pub use view::{ScratchEntry, ScratchListing};

mod folder;
mod view;

/// A normalized path relative to a scratch folder.
///
/// It follows the rules of [`super::WorkspacePath`], except that git repositories in
/// scratch are ordinary folders. It is a type of its own so that code allowed to change
/// scratch cannot be handed a project path.
#[derive(Clone, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ScratchPath(PathBuf);

impl ScratchPath {
    /// Normalizes and validates `path`.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::PathEscape`] for an absolute path or a `..` component.
    /// - [`ErrorKind::InvalidRequest`] on `path` for NUL bytes, or a path that is too long
    ///   or too deep.
    ///
    /// No side effects.
    pub fn new(path: impl AsRef<Path>) -> Result<Self, Error> {
        normalize(path.as_ref(), Folder::Scratch).map(Self)
    }

    /// Returns the scratch folder itself (empty).
    pub fn root() -> Self {
        Self::default()
    }

    /// Returns whether this is the scratch folder itself.
    pub fn is_root(&self) -> bool {
        self.0.as_os_str().is_empty()
    }

    /// The path without links that this one leads to in `folder`.
    pub(super) fn real_in(&self, folder: &Confined) -> Result<Self, Error> {
        folder.real_path(&self.0).map(Self)
    }

    /// Returns the relative path.
    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for ScratchPath {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl TryFrom<&str> for ScratchPath {
    type Error = Error;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<&Path> for ScratchPath {
    type Error = Error;

    fn try_from(value: &Path) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl fmt::Debug for ScratchPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("ScratchPath").field(&self.0).finish()
    }
}

impl fmt::Display for ScratchPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_root() {
            formatter.write_str(".")
        } else {
            write!(formatter, "{}", self.0.display())
        }
    }
}
