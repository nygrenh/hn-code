//! Read-only access to a session's scratch folder (0x090B to 0x090E).
//!
//! Paths are relative to the folder, with `/` between names. Chunk bounds are the postcard
//! maximum; the endpoint enforces the connection's negotiated `max_blob_chunk`.
use crate::prelude::*;

use id_base::SessionId;
use serde::{Deserialize, Serialize};

use crate::types::{End, MAX_BLOB_CHUNK_POSTCARD, MAX_PATH, UnixMillis, WireBytes, WireDigest};
use crate::validate::{BoundReason, bound, bytes, file_name, list, range, text};

/// Most entries of one [`ScratchPage`].
pub const MAX_SCRATCH_ENTRIES: usize = 512;
/// Most bytes of an entry's name, and of the cursor that a page continues with.
pub const MAX_SCRATCH_NAME: usize = 1_024;

fn path(value: &str, min: usize) -> Result<(), Error> {
    text("path", value, min, MAX_PATH)?;
    if value.contains('\0') {
        return Err(bound("path", BoundReason::Malformed));
    }
    Ok(())
}

fn cursor(field: &'static str, value: Option<&WireBytes>) -> Result<(), Error> {
    value.map_or(Ok(()), |value| bytes(field, value, 1, MAX_SCRATCH_NAME))
}

/// Lists one folder of a session's scratch folder in name order (0x090B).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListScratch {
    /// The session.
    pub session_id: SessionId,
    /// The folder; empty for the scratch folder itself.
    pub path: String,
    /// `next` of the page before.
    pub after: Option<WireBytes>,
    /// Most entries, 1..=[`MAX_SCRATCH_ENTRIES`]. A page may hold fewer.
    pub limit: u16,
}

impl Validate for ListScratch {
    fn validate(&self) -> Result<(), Error> {
        path(&self.path, 0)?;
        cursor("after", self.after.as_ref())?;
        range("limit", usize::from(self.limit), 1, MAX_SCRATCH_ENTRIES)
    }
}

open_code!(
    /// The type of a scratch entry, of the target for a link that leads to another entry.
    ScratchKind {
        FILE = 1 => "file",
        FOLDER = 2 => "folder",
        LINK = 3 => "link",
        OTHER = 4 => "other",
    }
);

/// Whether an entry can be named in a request.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ScratchNameW {
    /// `name` is the exact name.
    Exact,
    /// The real name is not UTF-8 or too long; `name` only resembles it.
    Unusable,
}

/// One entry of a folder.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScratchEntryW {
    /// The name. It may hold control characters.
    pub name: String,
    /// Whether `name` can be used in a path.
    pub form: ScratchNameW,
    /// The type.
    pub kind: ScratchKind,
    /// Whether the entry itself is a symbolic link.
    pub is_link: bool,
    /// Size in bytes; only meaningful for a file.
    pub size: u64,
    /// Last change of the content, where the filesystem keeps it.
    pub modified_ms: Option<UnixMillis>,
}

impl Validate for ScratchEntryW {
    fn validate(&self) -> Result<(), Error> {
        file_name("name", &self.name, MAX_SCRATCH_NAME)
    }
}

/// One page of a folder (0x090C).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScratchPage {
    /// The entries in the byte order of their names.
    pub entries: Vec<ScratchEntryW>,
    /// Opaque continuation; `None` once every entry was listed.
    pub next: Option<WireBytes>,
}

impl Validate for ScratchPage {
    fn validate(&self) -> Result<(), Error> {
        list("entries", &self.entries, 0, MAX_SCRATCH_ENTRIES)?;
        cursor("next", self.next.as_ref())
    }
}

/// Reads a range of a scratch file (0x090D).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadScratch {
    /// The session.
    pub session_id: SessionId,
    /// The file.
    pub path: String,
    /// Start offset.
    pub offset: u64,
    /// Length, 1..`max_blob_chunk`.
    pub len: u32,
    /// The version that earlier chunks came from; required beyond offset 0.
    pub stamp: Option<WireDigest>,
}

impl Validate for ReadScratch {
    fn validate(&self) -> Result<(), Error> {
        path(&self.path, 1)?;
        range("len", self.len as usize, 1, MAX_BLOB_CHUNK_POSTCARD)?;
        if self.offset > 0 && self.stamp.is_none() {
            return Err(bound("stamp", BoundReason::Malformed));
        }
        Ok(())
    }
}

/// One chunk of a scratch file (0x090E).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScratchChunk {
    /// Offset of `data`.
    pub offset: u64,
    /// Size of this version of the file.
    pub total_size: u64,
    /// Opaque; names this version of the file.
    pub stamp: WireDigest,
    /// Bytes.
    pub data: WireBytes,
    /// Whether this is the last chunk.
    pub end: End,
}

impl Validate for ScratchChunk {
    fn validate(&self) -> Result<(), Error> {
        bytes("data", &self.data, 0, MAX_BLOB_CHUNK_POSTCARD)
    }
}

wire_body! {
    ListScratch => LIST_SCRATCH,
    ScratchPage => SCRATCH_PAGE,
    ReadScratch => READ_SCRATCH,
    ScratchChunk => SCRATCH_CHUNK,
}
