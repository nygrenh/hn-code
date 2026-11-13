//! Parsing of `git worktree list --porcelain -z`.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use std::path::PathBuf;

/// One registered worktree.
#[derive(Debug, Default)]
pub(crate) struct WorktreeEntry {
    pub(crate) path: PathBuf,
    /// Full ref, such as `refs/heads/main`; `None` when detached or bare.
    pub(crate) branch: Option<String>,
    pub(crate) locked: bool,
    pub(crate) prunable: bool,
}

/// Parses NUL-terminated attribute lines; an empty line ends a record.
pub(crate) fn parse_worktree_list(output: &[u8]) -> Vec<WorktreeEntry> {
    let mut entries = Vec::new();
    let mut current: Option<WorktreeEntry> = None;
    for line in output.split(|byte| *byte == 0) {
        let line = String::from_utf8_lossy(line);
        if line.is_empty() {
            entries.extend(current.take());
            continue;
        }
        let (key, value) = line.split_once(' ').unwrap_or((&line, ""));
        match (key, current.as_mut()) {
            ("worktree", _) => {
                entries.extend(current.take());
                current = Some(WorktreeEntry {
                    path: PathBuf::from(value),
                    ..WorktreeEntry::default()
                });
            }
            ("branch", Some(entry)) => entry.branch = Some(value.to_owned()),
            ("locked", Some(entry)) => entry.locked = true,
            ("prunable", Some(entry)) => entry.prunable = true,
            _ => {}
        }
    }
    entries.extend(current);
    entries
}
