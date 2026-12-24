//! Which version of each project file a script has seen.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use folder::{FileStamp, WorkspacePath};
use integrity_base::BlobDigest;

/// One version of a file: its stamp, and its digest when it was read whole.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileVersion {
    stamp: FileStamp,
    digest: Option<BlobDigest>,
}

impl FileVersion {
    /// A version known only by its stamp, as after a partial read.
    pub const fn stamped(stamp: FileStamp) -> Self {
        Self {
            stamp,
            digest: None,
        }
    }

    /// A version whose whole content was read.
    pub const fn read_whole(stamp: FileStamp, digest: BlobDigest) -> Self {
        Self {
            stamp,
            digest: Some(digest),
        }
    }

    /// Returns the stamp.
    pub const fn stamp(&self) -> &FileStamp {
        &self.stamp
    }

    /// Returns the digest of the whole content, when it was read.
    pub const fn digest(&self) -> Option<&BlobDigest> {
        self.digest.as_ref()
    }

    /// Whether both are the same content, as far as it is known: digests decide when both
    /// are there, stamps otherwise.
    pub fn is_same(&self, other: &Self) -> bool {
        match (self.digest, other.digest) {
            (Some(left), Some(right)) => left == right,
            _ => self.stamp == other.stamp,
        }
    }
}

/// The project files one script has read or written, so that a write from old text can be
/// refused. Open and object-safe.
///
/// Calls are short and never wait on I/O. The number of files is bounded; the oldest entry is
/// forgotten first, and its file then counts as never read.
pub trait ReadLedger: Send + Sync {
    /// Records the version of `path` that the script has now seen, replacing an earlier one.
    fn record(&self, path: &WorkspacePath, version: FileVersion);

    /// Returns the version of `path` the script saw last; `None` when it never read it.
    fn last(&self, path: &WorkspacePath) -> Option<FileVersion>;
}
