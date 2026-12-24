//! The change a call proposes, as an approval listing carries it.
use crate::prelude::*;

use serde::{Deserialize, Serialize};

use crate::types::{BlobRefW, FileChangeW};
use crate::validate::{BoundReason, bound, list, text};

const MAX_DIFF_FILES: usize = 32;
const MAX_DIFF_PATH: usize = 256;

/// Inline summary of a diff; the full diff is the blob.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiffSummaryW {
    /// The full diff.
    pub blob: BlobRefW,
    /// The first files in path order, at most 32.
    pub files: Vec<DiffFileW>,
    /// All changed files.
    pub files_total: u32,
    /// Inserted lines.
    pub insertions: u32,
    /// Deleted lines.
    pub deletions: u32,
}

impl Validate for DiffSummaryW {
    fn validate(&self) -> Result<(), Error> {
        self.blob.validate()?;
        list("diff.files", &self.files, 0, MAX_DIFF_FILES)?;
        if self.files.len() as u64 > u64::from(self.files_total) {
            return Err(bound("diff.files_total", BoundReason::Malformed));
        }
        Ok(())
    }
}

/// One file of a [`DiffSummaryW`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiffFileW {
    /// Path, elided in the middle when longer than 256 bytes.
    pub path: String,
    /// Kind of change.
    pub change: FileChangeW,
    /// Inserted lines.
    pub insertions: u32,
    /// Deleted lines.
    pub deletions: u32,
}

impl Validate for DiffFileW {
    fn validate(&self) -> Result<(), Error> {
        text("diff.path", &self.path, 1, MAX_DIFF_PATH)
    }
}
