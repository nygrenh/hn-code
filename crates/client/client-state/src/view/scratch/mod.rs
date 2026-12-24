//! A session's scratch folder: pages of entries, and files read part by part.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use event_records::re_exports::BlobDigest;
use time_base::Timestamp;

pub use file::{MAX_SCRATCH_RESTARTS, ScratchContents, ScratchFile, ScratchFileStep};

use super::codes::ScratchKind;

mod file;

/// An entry's name. Show it escaped: it may hold control characters and line breaks.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum ScratchName {
    /// The exact name, usable in a path.
    Exact(String),
    /// A likeness of a name that is not UTF-8 or too long. It cannot be opened.
    Unusable(String),
}

impl ScratchName {
    /// The name to show.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Exact(name) | Self::Unusable(name) => name,
        }
    }

    /// The path of this entry in `folder`, which is empty for the scratch folder itself.
    /// `None` when the entry cannot be opened.
    pub fn path_in(&self, folder: &str) -> Option<String> {
        match self {
            Self::Exact(name) if folder.is_empty() => Some(name.clone()),
            Self::Exact(name) => Some(format!("{folder}/{name}")),
            Self::Unusable(_) => None,
        }
    }
}

/// One entry of a scratch folder.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScratchEntryView {
    /// The name.
    pub name: ScratchName,
    /// The type; for a link inside the scratch folder, that of its target.
    pub kind: ScratchKind,
    /// Whether the entry itself is a symbolic link.
    pub is_link: bool,
    /// Size in bytes; only meaningful for a file.
    pub size: u64,
    /// When the contents last changed, where the master's filesystem tells.
    pub modified: Option<Timestamp>,
}

/// Where the next page of a folder starts; opaque.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ScratchCursor(pub(crate) Vec<u8>);

impl ScratchCursor {
    /// The cursor with these bytes, as a master sent them.
    pub const fn from_bytes(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    /// The bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// One page of a folder, in the byte order of the names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScratchPageView {
    /// The entries.
    pub entries: Vec<ScratchEntryView>,
    /// `after` of the next page; `None` once every entry was listed.
    pub next: Option<ScratchCursor>,
}

/// Names one version of a file; opaque.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ScratchStamp(pub(crate) BlobDigest);

impl ScratchStamp {
    /// The stamp with these bytes, as a master sent them.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(BlobDigest::from_bytes(bytes))
    }
}

/// One part of a scratch file.
#[derive(Clone, Eq, PartialEq)]
pub struct ScratchChunkView {
    /// Offset of `data`.
    pub offset: u64,
    /// Size of this version of the file.
    pub total_size: u64,
    /// The version.
    pub stamp: ScratchStamp,
    /// The bytes.
    pub data: Vec<u8>,
    /// Whether this is the end of the file.
    pub last: bool,
}

impl std::fmt::Debug for ScratchChunkView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ScratchChunkView")
            .field("offset", &self.offset)
            .field("total_size", &self.total_size)
            .field("len", &self.data.len())
            .field("last", &self.last)
            .finish_non_exhaustive()
    }
}

/// Why the master refused a scratch path.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScratchProblem {
    /// Nothing is there, or not any more.
    Missing,
    /// A folder was asked for and this is none.
    NotFolder,
    /// A file was asked for and this is a folder.
    IsFolder,
    /// A pipe, socket or device.
    NotFile,
    /// The path leads out of the scratch folder.
    Outside,
    /// The name is not UTF-8, so no request can name it.
    NotUtf8,
    /// The master may not read it.
    Denied,
    /// The file changed while it was read.
    Changed,
}
