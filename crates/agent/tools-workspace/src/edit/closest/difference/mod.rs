//! The first difference between a place in a file and the text an `edit` asked for.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};
use std::{
    ops::Range,
    time::{Duration, Instant},
};

use super::{
    fold::{Fold, is_space},
    word_start,
};

/// Lines of the file looked at above the place, where the text may begin.
const LINES_ABOVE: usize = 5;
/// Most lines compared.
const MAX_LINES: usize = 400;
/// After this the comparison of lines stops minimizing.
const TIMEOUT: Duration = Duration::from_millis(100);
/// Characters quoted from each side.
const MAX_QUOTED: usize = 40;

/// Where in the file, in bytes, and what differs there.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct Difference {
    pub(super) at: usize,
    pub(super) text: String,
}

impl Difference {
    fn new(at: usize, there: &str, old: &str) -> Self {
        Self {
            at,
            text: format!("the file has {there} where old has {old}"),
        }
    }

    pub(super) fn spaces(at: usize, there: &str, old: &str) -> Self {
        Self::new(at, &spaces(there), &spaces(old))
    }

    pub(super) fn moved(mut self, by: usize) -> Self {
        self.at += by;
        self
    }
}

/// Compares character by character; `there` may go on after the end of `old`.
pub(super) fn first_difference(there: &str, old: &str) -> Option<Difference> {
    let same: usize = there
        .chars()
        .zip(old.chars())
        .take_while(|(left, right)| left == right)
        .map(|(left, _)| left.len_utf8())
        .sum();
    let (rest, wanted) = (there.get(same..)?, old.get(same..)?);
    let next = wanted.chars().next()?;
    let found = rest.chars().next();
    if is_space(next) || found.is_some_and(is_space) {
        let start = old.get(..same)?.trim_end_matches(is_space).len();
        let run = |text: &str| {
            let run = text.get(start..).unwrap_or_default();
            let length = run.len() - run.trim_start_matches(is_space).len();
            run.get(..length).unwrap_or_default().to_owned()
        };
        return Some(Difference::spaces(same, &run(there), &run(old)));
    }
    let start = word_start(old, same);
    let quote = |text: &str, first| quoted(text.get(start..).unwrap_or_default(), first);
    Some(Difference::new(
        same,
        &quote(there, found),
        &quote(old, Some(next)),
    ))
}

/// Compares whole lines, by what is left of them after folding.
///
/// `lines` is the place in the file; `starts` are the bytes where the file's lines begin.
pub(super) fn first_line_difference(
    file: &str,
    starts: &[usize],
    lines: Range<usize>,
    old: &str,
) -> Option<Difference> {
    let line_at = |line: usize| {
        let start = *starts.get(line)?;
        Some((start, file.get(start..)?.lines().next().unwrap_or_default()))
    };
    let first = lines.start.saturating_sub(LINES_ABOVE);
    let there: Vec<(usize, &str)> = (first..lines.end)
        .filter_map(line_at)
        .filter(|(_, text)| !text.trim().is_empty())
        .take(MAX_LINES)
        .collect();
    let wanted: Vec<&str> = old
        .lines()
        .filter(|text| !text.trim().is_empty())
        .take(MAX_LINES)
        .collect();
    let there_keys: Vec<String> = there
        .iter()
        .map(|(_, text)| Fold::new(text).text())
        .collect();
    let wanted_keys: Vec<String> = wanted.iter().map(|text| Fold::new(text).text()).collect();
    // The text may begin and end inside a line.
    let is_part = |(line, asked): (usize, usize)| {
        let (Some(line), Some(key)) = (there_keys.get(line), wanted_keys.get(asked)) else {
            return true;
        };
        line == key
            || (asked == 0 && line.ends_with(key.as_str()))
            || (asked + 1 == wanted_keys.len() && line.starts_with(key.as_str()))
    };
    let pair = |(line, asked): (usize, usize)| {
        let ((start, line), old) = (there.get(line)?, wanted.get(asked)?);
        let indent = line.len() - line.trim_start().len();
        first_difference(line.trim(), old.trim()).map(|found| found.moved(start + indent))
    };
    let ops = capture_diff_slices_deadline(
        Algorithm::Myers,
        &there_keys,
        &wanted_keys,
        Some(Instant::now() + TIMEOUT),
    );
    if !ops.iter().any(|op| matches!(op, DiffOp::Equal { .. })) {
        let above = there
            .iter()
            .take_while(|(start, _)| starts.get(lines.start).is_some_and(|first| start < first))
            .count();
        let mut pairs = (above..there.len()).zip(0..wanted.len());
        return pair(pairs.find(|pair| !is_part(*pair))?);
    }
    for (at, op) in ops.iter().enumerate() {
        let (mut left, mut right) = (op.old_range(), op.new_range());
        match op {
            DiffOp::Equal { .. } => {}
            // Lines above and below the place are not part of the text.
            DiffOp::Delete { .. } if at == 0 || at + 1 == ops.len() => {}
            DiffOp::Delete { .. } => {
                let (start, line) = there.get(left.start)?;
                return Some(Difference {
                    at: *start,
                    text: format!("old leaves out the line {}", quoted(line.trim(), None)),
                });
            }
            DiffOp::Insert { .. } => {
                let line = wanted.get(right.start)?;
                let next = there.get(left.start).or(there.last())?;
                return Some(Difference {
                    at: next.0,
                    text: format!(
                        "old has the line {}, which the file does not have there",
                        quoted(line.trim(), None)
                    ),
                });
            }
            DiffOp::Replace { .. } => {
                if at == 0 {
                    // The lines before the first common one belong together from the bottom.
                    let both = left.len().min(right.len());
                    left.start = left.end - both;
                    right.start = right.end - both;
                }
                if let Some(found) = left.zip(right).find(|pair| !is_part(*pair)) {
                    return pair(found);
                }
            }
        }
    }
    None
}

/// The start of `text` in backticks, with the code point of a `first` character that is not ASCII.
fn quoted(text: &str, first: Option<char>) -> String {
    let line = text.lines().next().unwrap_or_default().trim_end();
    if line.is_empty() {
        return "nothing more".to_owned();
    }
    let mut rest = line.chars();
    let shown: String = rest.by_ref().take(MAX_QUOTED).collect();
    let more = if rest.next().is_some() { "..." } else { "" };
    let code = first
        .filter(|first| !first.is_ascii())
        .map_or_else(String::new, |first| {
            format!(" (U+{:04X})", u32::from(first))
        });
    format!("`{shown}{more}`{code}")
}

/// Whitespace in words, such as `1 newline, 4 spaces`.
fn spaces(text: &str) -> String {
    const MAX_RUNS: usize = 4;
    let characters: Vec<char> = text.chars().collect();
    let mut runs: Vec<String> = characters
        .chunk_by(|left, right| left == right)
        .take(MAX_RUNS)
        .map(|run| {
            let name = match run.first() {
                Some(' ') => "space".to_owned(),
                Some('\t') => "tab".to_owned(),
                Some('\n') => "newline".to_owned(),
                Some('\r') => "carriage return".to_owned(),
                other => format!("U+{:04X}", other.copied().map_or(0, u32::from)),
            };
            let plural = if run.len() == 1 { "" } else { "s" };
            format!("{} {name}{plural}", run.len())
        })
        .collect();
    if characters.chunk_by(|left, right| left == right).count() > MAX_RUNS {
        runs.push("...".to_owned());
    }
    if runs.is_empty() {
        "no whitespace".to_owned()
    } else {
        runs.join(", ")
    }
}
