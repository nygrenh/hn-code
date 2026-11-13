//! Status and diff inspection values.
use crate::prelude::*;

use crate::{Revision, WorktreePath};
use base::BoxFuture;
use std::fmt;

/// Status entries an inspection reports before it truncates, by default.
const DEFAULT_MAX_STATUS_ENTRIES: usize = 10_000;
const STATUS_CODES: &[u8] = b" MTADRCU?!";

/// Receives diff bytes that exceed the inline bound. Open and object-safe.
///
/// The session runtime implements it over its spool file and stores the result
/// as a blob. Callers own the deadline; the adapter stops writing on expiry.
pub trait OutputSink: Send {
    /// Appends `chunk`.
    ///
    /// # Errors
    ///
    /// A sink failure aborts the inspection with that error; bytes already
    /// written stay in the sink.
    fn write<'a>(&'a mut self, chunk: &'a [u8]) -> BoxFuture<'a, Result<(), Error>>;
}

/// Bounds for one diff: an inline bound and a hard total bound.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DiffLimits {
    inline_bytes: usize,
    max_bytes: u64,
}

impl DiffLimits {
    /// The defaults: a 4 KiB inline preview and a 64 MiB total, matching the
    /// tool-output preview and the blob upload bound.
    pub const DEFAULT: Self = Self {
        inline_bytes: 4 * 1024,
        max_bytes: 64 * 1024 * 1024,
    };

    /// Creates diff limits.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] on `diff_limits` when a bound is zero
    /// or the inline bound exceeds the total. No side effects.
    pub fn new(inline_bytes: usize, max_bytes: u64) -> Result<Self, Error> {
        if inline_bytes == 0 || max_bytes == 0 || inline_bytes as u64 > max_bytes {
            return Err(worktree_err!(
                InvalidRequest {
                    field: "diff_limits"
                },
                "diff limits are invalid"
            ));
        }
        Ok(Self {
            inline_bytes,
            max_bytes,
        })
    }

    /// Returns the largest diff returned inline.
    pub const fn inline_bytes(&self) -> usize {
        self.inline_bytes
    }

    /// Returns the most bytes written to the sink; the rest is dropped.
    pub const fn max_bytes(&self) -> u64 {
        self.max_bytes
    }
}

impl Default for DiffLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Whether an inspection computes a diff.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DiffRequest {
    /// Status only.
    Skip,
    /// Tracked changes of the working tree (staged and unstaged) against `base`.
    AgainstBase {
        /// The revision to diff against, usually the workspace base.
        base: Revision,
        /// Inline and total bounds.
        limits: DiffLimits,
    },
}

/// What [`crate::Workspace::inspect`] reads.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InspectRequest {
    worktree: WorktreePath,
    diff: DiffRequest,
    max_status_entries: usize,
}

impl InspectRequest {
    /// Inspects `worktree` with the default status bound.
    pub const fn new(worktree: WorktreePath, diff: DiffRequest) -> Self {
        Self {
            worktree,
            diff,
            max_status_entries: DEFAULT_MAX_STATUS_ENTRIES,
        }
    }

    /// Replaces the status entry bound; zero is raised to one.
    #[must_use]
    pub fn with_max_status_entries(mut self, max: usize) -> Self {
        self.max_status_entries = max.max(1);
        self
    }

    /// Returns the worktree.
    pub const fn worktree(&self) -> &WorktreePath {
        &self.worktree
    }

    /// Returns the diff request.
    pub const fn diff(&self) -> &DiffRequest {
        &self.diff
    }

    /// Returns the status entry bound.
    pub const fn max_status_entries(&self) -> usize {
        self.max_status_entries
    }
}

/// One `git status --porcelain=v1` entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StatusEntry {
    code: [u8; 2],
    path: String,
    original: Option<String>,
}

impl StatusEntry {
    /// Creates an entry from a two-letter porcelain code (`XY`), the path, and
    /// the rename or copy source when there is one.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] on `status` for an unknown code or
    /// an empty path. No side effects.
    pub fn new(code: [u8; 2], path: String, original: Option<String>) -> Result<Self, Error> {
        if !code.iter().all(|byte| STATUS_CODES.contains(byte)) || path.is_empty() {
            return Err(worktree_err!(
                InvalidRequest { field: "status" },
                "status entry is invalid"
            ));
        }
        Ok(Self {
            code,
            path,
            original,
        })
    }

    /// Returns the index status letter (`X`).
    pub const fn index(&self) -> char {
        let [index, _] = self.code;
        index as char
    }

    /// Returns the worktree status letter (`Y`).
    pub const fn worktree(&self) -> char {
        let [_, worktree] = self.code;
        worktree as char
    }

    /// Returns whether git does not track the path.
    pub fn is_untracked(&self) -> bool {
        self.code == *b"??"
    }

    /// Returns the path relative to the worktree root (lossy for non-UTF-8).
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Returns the rename or copy source.
    pub fn original(&self) -> Option<&str> {
        self.original.as_deref()
    }
}

/// Bounded worktree status. Ignored files are not listed.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct WorkspaceStatus {
    entries: Vec<StatusEntry>,
    truncated: bool,
}

impl WorkspaceStatus {
    /// Creates a status that lists every entry.
    pub const fn complete(entries: Vec<StatusEntry>) -> Self {
        Self {
            entries,
            truncated: false,
        }
    }

    /// Creates a status whose list stopped at its bound.
    pub const fn truncated(entries: Vec<StatusEntry>) -> Self {
        Self {
            entries,
            truncated: true,
        }
    }

    /// Returns the entries.
    pub fn entries(&self) -> &[StatusEntry] {
        &self.entries
    }

    /// Returns whether more entries exist than were listed.
    pub const fn is_truncated(&self) -> bool {
        self.truncated
    }

    /// Returns whether the worktree has no change, staged or not, and no untracked file.
    pub fn is_clean(&self) -> bool {
        self.entries.is_empty() && !self.truncated
    }
}

/// Where the diff of an inspection went.
#[derive(Clone, Eq, PartialEq)]
pub enum DiffOutput {
    /// No diff was requested.
    Skipped,
    /// The whole diff, within the inline bound (lossy UTF-8).
    Inline(String),
    /// The diff exceeded the inline bound and went to the sink.
    Sunk {
        /// Bytes written to the sink, at most [`DiffLimits::max_bytes`].
        bytes: u64,
        /// The first inline-bound bytes (lossy UTF-8, cut at a character boundary).
        preview: String,
        /// Whether the diff exceeded the total bound and the rest was dropped.
        truncated: bool,
    },
}

impl fmt::Debug for DiffOutput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Skipped => formatter.write_str("Skipped"),
            Self::Inline(text) => formatter
                .debug_struct("Inline")
                .field("bytes", &text.len())
                .finish(),
            Self::Sunk {
                bytes, truncated, ..
            } => formatter
                .debug_struct("Sunk")
                .field("bytes", bytes)
                .field("truncated", truncated)
                .finish(),
        }
    }
}

/// The result of [`crate::Workspace::inspect`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Inspection {
    head: Revision,
    status: WorkspaceStatus,
    diff: DiffOutput,
}

impl Inspection {
    /// Assembles an inspection.
    pub const fn new(head: Revision, status: WorkspaceStatus, diff: DiffOutput) -> Self {
        Self { head, status, diff }
    }

    /// Returns the worktree HEAD.
    pub const fn head(&self) -> &Revision {
        &self.head
    }

    /// Returns the status.
    pub const fn status(&self) -> &WorkspaceStatus {
        &self.status
    }

    /// Returns the diff output.
    pub const fn diff(&self) -> &DiffOutput {
        &self.diff
    }
}
