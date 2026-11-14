//! Line diffs of one file for `edit` and `write`.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use agent::{FileChange, FileDiff, Hunk, Line, LineOp, StructuredDiff};
use similar::{Algorithm, ChangeTag, TextDiff};
use std::time::Duration;

/// Context lines around each hunk.
const CONTEXT_LINES: usize = 3;
/// After this the diff stops minimizing; it stays correct.
const DIFF_TIMEOUT: Duration = Duration::from_secs(2);

/// The diff from `old` to `new` of the file at `path`.
pub(crate) fn file_diff(path: String, change: FileChange, old: &str, new: &str) -> StructuredDiff {
    let diff = TextDiff::configure()
        .algorithm(Algorithm::Myers)
        .timeout(DIFF_TIMEOUT)
        .diff_lines(old, new);
    let hunks = diff
        .grouped_ops(CONTEXT_LINES)
        .iter()
        .filter_map(|group| {
            let first = group.first()?;
            let last = group.last()?;
            let old_range = first.old_range().start..last.old_range().end;
            let new_range = first.new_range().start..last.new_range().end;
            let lines = group
                .iter()
                .flat_map(|op| diff.iter_changes(op))
                .map(|change| Line {
                    op: match change.tag() {
                        ChangeTag::Equal => LineOp::Context,
                        ChangeTag::Delete => LineOp::Delete,
                        ChangeTag::Insert => LineOp::Insert,
                    },
                    text: strip_terminator(change.value()).to_owned(),
                })
                .collect();
            Some(Hunk {
                old_start: line_number(old_range.start + 1),
                old_len: line_number(old_range.len()),
                new_start: line_number(new_range.start + 1),
                new_len: line_number(new_range.len()),
                lines,
            })
        })
        .collect();
    StructuredDiff {
        files: vec![FileDiff {
            path,
            old_path: None,
            change,
            hunks,
        }],
    }
}

fn strip_terminator(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

fn line_number(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}
