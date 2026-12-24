//! Bounds of a script's file access.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::time::Duration;

const MIB: u64 = 1024 * 1024;

/// What one script may read, list and keep in scratch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptFileLimits {
    /// Largest file that is read.
    pub read_bytes: u64,
    /// Most entries of one listing; a larger one fails.
    pub list_entries: usize,
    /// One file request, from the wait for a worker to its end.
    pub deadline: Duration,
    /// Size of the scratch folder above which scripts write nothing more there.
    pub scratch_bytes: u64,
    /// Free disk space that script writes leave for the session's own commits.
    pub free_bytes: u64,
}

impl Default for ScriptFileLimits {
    fn default() -> Self {
        Self {
            read_bytes: 16 * MIB,
            list_entries: agent::MAX_TREE_ENTRIES,
            deadline: Duration::from_secs(30),
            scratch_bytes: 1024 * MIB,
            free_bytes: 1024 * MIB,
        }
    }
}
