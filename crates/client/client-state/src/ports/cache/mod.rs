//! Keys and rows of the optional client cache.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::fmt;

use id_base::{ProfileId, ProjectId, SessionId};

/// Byte bound of one encoded catalog row.
pub const MAX_CATALOG_ROW_BYTES: usize = 16 * 1024;

/// A feed whose position the cache keeps.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CursorScope {
    /// The project feed.
    Projects,
    /// The session-list feed.
    Sessions,
    /// The profile feed.
    Profiles,
    /// The attention feed.
    Attention,
    /// One session's queue feed.
    Queue(SessionId),
}

/// A stored feed position.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CachedCursor {
    /// The feed.
    pub scope: CursorScope,
    /// The position.
    pub cursor: u64,
}

/// The identity of one cached catalog row.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CatalogKey {
    /// A project.
    Project(ProjectId),
    /// A session-list entry.
    Session(SessionId),
    /// A model profile (never its secret).
    Profile(ProfileId),
    /// A session's attention entry.
    Attention(SessionId),
}

/// One cached catalog row; the caller owns the encoding of `row`.
#[derive(Clone, Eq, PartialEq)]
pub struct CatalogRow {
    /// The row's identity.
    pub key: CatalogKey,
    /// The master's change sequence of this version.
    pub change_seq: u64,
    /// The encoded row, at most [`MAX_CATALOG_ROW_BYTES`].
    pub row: Vec<u8>,
}

impl fmt::Debug for CatalogRow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CatalogRow")
            .field("key", &self.key)
            .field("change_seq", &self.change_seq)
            .field("len", &self.row.len())
            .finish()
    }
}
