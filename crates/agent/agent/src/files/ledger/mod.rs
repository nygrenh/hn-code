//! Which version of each project file a conversation has seen.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use folder::WorkspacePath;
use integrity_base::BlobDigest;

/// How a script came to know a file. Versions are digests of the whole content.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sighting {
    /// It read or wrote the whole content.
    Whole(BlobDigest),
    /// It read some of the content, or wrote it without learning how that ended; `None` when
    /// the version is not known.
    Part(Option<BlobDigest>),
    /// Its edit replaced `from` by `to`, without showing it the rest of the file.
    Edit {
        /// The content before the edit.
        from: BlobDigest,
        /// The content after the edit.
        to: BlobDigest,
    },
}

/// What a write over the present version of a file would do to what others wrote.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Standing {
    /// The conversation never saw the file.
    Unseen,
    /// The present version is the one it saw.
    Current,
    /// It saw another version, so a write could undo somebody's change.
    Changed,
    /// It may have seen another version: what it saw was not all kept.
    Unknown,
}

/// The project files one branch of a conversation has seen, so that a write from old text can
/// be refused. Open and object-safe.
///
/// Calls are short and never wait on I/O. Only [`Sighting::Whole`] replaces a version by a
/// different one it does not build on: after a change, a part does not show all of it.
pub trait ReadLedger: Send + Sync {
    /// Records what a script now knows of `path`, which has no links in it.
    fn record(&self, path: &WorkspacePath, sighting: Sighting);

    /// Compares what was seen of `path`, which has no links in it, with its `present` content.
    fn compare(&self, path: &WorkspacePath, present: &BlobDigest) -> Standing;
}
