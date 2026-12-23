//! Bounds and options of one walk.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

/// Names a walk reads at most by default, ignored ones included.
const DEFAULT_MAX_EXAMINED: usize = 200_000;

/// What a walk does with entries that git ignores.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IgnoredFiles {
    /// Leaves them out and does not enter ignored folders.
    Skip,
    /// Treats them like any other entry.
    Include,
}

/// Bounds of one walk. Zero values are raised to one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WalkLimits {
    max_entries: usize,
    max_depth: usize,
    max_examined: usize,
    ignored: IgnoredFiles,
}

impl WalkLimits {
    /// Creates bounds; depth 1 lists only the directory's own entries.
    pub fn new(max_entries: usize, max_depth: usize, ignored: IgnoredFiles) -> Self {
        let max_entries = max_entries.max(1);
        Self {
            max_entries,
            max_depth: max_depth.max(1),
            max_examined: DEFAULT_MAX_EXAMINED.max(max_entries),
            ignored,
        }
    }

    /// Replaces the bound on names read, which also counts ignored entries.
    ///
    /// The directory in which it is reached is listed in part, and which names
    /// that part holds depends on the filesystem.
    #[must_use]
    pub fn with_max_examined(mut self, max_examined: usize) -> Self {
        self.max_examined = max_examined.max(1);
        self
    }

    /// Returns the most entries returned.
    pub const fn max_entries(&self) -> usize {
        self.max_entries
    }

    /// Returns the deepest level descended into.
    pub const fn max_depth(&self) -> usize {
        self.max_depth
    }

    /// Returns the most names read from directories.
    pub const fn max_examined(&self) -> usize {
        self.max_examined
    }

    /// Returns what happens to ignored entries.
    pub const fn ignored(&self) -> IgnoredFiles {
        self.ignored
    }
}
