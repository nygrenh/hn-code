//! What tells cheaply whether a file changed.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{fs::Metadata, time::SystemTime};

/// Size, times and identity of a file at one moment.
///
/// Different stamps mean the file may have changed; equal stamps mean it did not, as far as
/// the filesystem's clock can tell.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileStamp {
    size: u64,
    /// `None` where the filesystem keeps no modification time.
    modified: Option<SystemTime>,
    identity: Identity,
}

/// Inode and the time of its last change; they catch a replaced file with a restored time.
#[cfg(unix)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Identity {
    device: u64,
    inode: u64,
    changed: (i64, i64),
}

/// Stable Rust reads no file identity here, so size and time decide.
#[cfg(not(unix))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Identity;

impl FileStamp {
    /// Returns the size in bytes.
    pub const fn size(&self) -> u64 {
        self.size
    }
}

impl From<&Metadata> for FileStamp {
    fn from(metadata: &Metadata) -> Self {
        Self {
            size: metadata.len(),
            modified: metadata.modified().ok(),
            identity: Identity::from(metadata),
        }
    }
}

#[cfg(unix)]
impl From<&Metadata> for Identity {
    fn from(metadata: &Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}

#[cfg(not(unix))]
impl From<&Metadata> for Identity {
    fn from(_metadata: &Metadata) -> Self {
        Self
    }
}
