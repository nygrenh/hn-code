//! Works by path: stable Rust opens nothing relative to an open folder here.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use super::{Description, EntryKind};

/// Opens `path`, relative to the folder `root`, for reading.
pub(in crate::files) fn open_file(root: &Path, path: &Path) -> io::Result<File> {
    File::open(root.join(path))
}

/// Describes the entry `path` itself, relative to the folder `root`.
pub(in crate::files) fn describe(root: &Path, path: &Path) -> io::Result<Description> {
    let metadata = fs::symlink_metadata(root.join(path))?;
    Ok(Description {
        kind: EntryKind::from(&metadata),
        size: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

/// A folder to list.
#[derive(Debug)]
pub(in crate::files) struct OpenFolder(PathBuf);

impl OpenFolder {
    /// Names the folder `path`, relative to the folder `root`.
    pub(in crate::files) fn open(root: &Path, path: &Path) -> io::Result<Self> {
        Ok(Self(root.join(path)))
    }

    /// Iterates over the names in the folder, in no order.
    pub(in crate::files) fn names(
        &self,
    ) -> io::Result<impl Iterator<Item = io::Result<OsString>> + use<>> {
        Ok(fs::read_dir(&self.0)?.map(|entry| Ok(entry?.file_name())))
    }

    /// Describes the entry `name` itself.
    pub(in crate::files) fn describe(&self, name: &OsStr) -> io::Result<Description> {
        describe(&self.0, Path::new(name))
    }
}
