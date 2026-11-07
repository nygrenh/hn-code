//! Diff values produced by tools.
//!
//! These are passive records; the actor converts [`StructuredDiff`] to its
//! blob form and adds the blob reference to the event's summary.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use std::fmt;

const MAX_SUMMARY_FILES: usize = 32;

/// How a file changed.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FileChange {
    /// The file is new.
    Added,
    /// The file's contents changed.
    Modified,
    /// The file is gone.
    Deleted,
    /// The file moved from `old_path`.
    Renamed,
}

/// The role of one line in a hunk.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum LineOp {
    /// Unchanged.
    Context,
    /// Inserted.
    Insert,
    /// Deleted.
    Delete,
}

/// One line of a hunk.
#[derive(Clone, Eq, Hash, PartialEq)]
pub struct Line {
    /// The line's role.
    pub op: LineOp,
    /// The line, without its terminator.
    pub text: String,
}

impl fmt::Debug for Line {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Line")
            .field("op", &self.op)
            .field("text_bytes", &self.text.len())
            .finish()
    }
}

/// A contiguous group of changed lines.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Hunk {
    /// First line in the old file, from 1.
    pub old_start: u32,
    /// Lines covered in the old file.
    pub old_len: u32,
    /// First line in the new file, from 1.
    pub new_start: u32,
    /// Lines covered in the new file.
    pub new_len: u32,
    /// The hunk's lines, in order.
    pub lines: Vec<Line>,
}

/// The changes to one file.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct FileDiff {
    /// Path relative to the workspace root.
    pub path: String,
    /// Previous path of a renamed file.
    pub old_path: Option<String>,
    /// How the file changed.
    pub change: FileChange,
    /// The file's hunks, in order.
    pub hunks: Vec<Hunk>,
}

/// A full diff.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct StructuredDiff {
    /// Changed files.
    pub files: Vec<FileDiff>,
}

/// Counts for one file in a [`DiffSummary`].
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct DiffFileSummary {
    /// Path relative to the workspace root.
    pub path: String,
    /// How the file changed.
    pub change: FileChange,
    /// Inserted lines.
    pub insertions: u32,
    /// Deleted lines.
    pub deletions: u32,
}

/// Counts for a whole diff.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct DiffSummary {
    /// The first files in path order, within the `DiffSummary` event bound.
    pub files: Vec<DiffFileSummary>,
    /// Number of changed files, at least `files.len()`.
    pub files_total: u32,
    /// Inserted lines across all files.
    pub insertions: u32,
    /// Deleted lines across all files.
    pub deletions: u32,
}

impl DiffSummary {
    /// Computes the summary of `diff`. Counters saturate.
    pub fn of(diff: &StructuredDiff) -> Self {
        let mut files: Vec<DiffFileSummary> = diff.files.iter().map(summarize_file).collect();
        let insertions = files
            .iter()
            .fold(0_u32, |total, file| total.saturating_add(file.insertions));
        let deletions = files
            .iter()
            .fold(0_u32, |total, file| total.saturating_add(file.deletions));
        let files_total = u32::try_from(files.len()).unwrap_or(u32::MAX);
        files.sort_by(|left, right| left.path.cmp(&right.path));
        files.truncate(MAX_SUMMARY_FILES);
        Self {
            files,
            files_total,
            insertions,
            deletions,
        }
    }
}

fn summarize_file(file: &FileDiff) -> DiffFileSummary {
    let count = |op| {
        let lines = file.hunks.iter().flat_map(|hunk| &hunk.lines);
        u32::try_from(lines.filter(|line| line.op == op).count()).unwrap_or(u32::MAX)
    };
    DiffFileSummary {
        path: file.path.clone(),
        change: file.change,
        insertions: count(LineOp::Insert),
        deletions: count(LineOp::Delete),
    }
}
