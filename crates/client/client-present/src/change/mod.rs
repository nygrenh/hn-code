//! The change a waiting `write` would make: its stored diff and the words around it.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::view::{DiffSummaryView, FileChange};

use crate::ToolKind;

#[cfg(test)]
mod tests;

/// Characters kept of one line; the rest is counted.
const MAX_LINE_CHARS: usize = 2_000;

/// What a line of a change does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChangeMark {
    /// Unchanged.
    Same,
    /// Added.
    Added,
    /// Removed.
    Removed,
    /// Unchanged lines were left out here; it has no text.
    Gap,
}

/// One line of a change.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChangeLine {
    /// What it does.
    pub mark: ChangeMark,
    /// Its line in the new file, or in the old one when removed; 0 for a gap.
    pub number: u32,
    /// The text; a very long line ends with what was left out.
    pub text: String,
}

/// The whole effect of a change, when it says more than its line counts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Effect {
    Lines,
    Empties,
    LineBreaks,
}

/// The diff of one file, read back from the unified text the master stored.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProposedChange {
    path: String,
    headline: String,
    lines: Vec<ChangeLine>,
    last_number: u32,
    hidden: usize,
    shortened: bool,
}

impl ProposedChange {
    /// Reads `text` and keeps its first `keep` lines; `None` when it is not one file's diff
    /// or does not have the line counts of `summary`.
    pub fn read(text: &str, summary: &DiffSummaryView, keep: usize) -> Option<Self> {
        let mut reader = Reader::new(text, keep);
        let path = reader.files()?;
        while reader.hunk()? {}
        if (reader.added, reader.removed) != (summary.insertions, summary.deletions) {
            return None;
        }
        let headline = match reader.effect() {
            Effect::Lines => change_headline(summary),
            Effect::Empties => empties(summary.deletions),
            Effect::LineBreaks => "Changes only line breaks".to_owned(),
        };
        Some(Self {
            path: path.to_owned(),
            headline,
            last_number: reader.last_number,
            lines: reader.lines,
            hidden: reader.hidden,
            shortened: reader.shortened,
        })
    }

    /// The file's path in the project.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// What the change does, such as `Adds 3 lines, removes 1`.
    pub fn headline(&self) -> &str {
        &self.headline
    }

    /// The lines kept, with a gap between places that are apart.
    pub fn lines(&self) -> &[ChangeLine] {
        &self.lines
    }

    /// The highest line number among the kept lines.
    pub const fn last_number(&self) -> u32 {
        self.last_number
    }

    /// Lines after the kept ones.
    pub const fn hidden(&self) -> usize {
        self.hidden
    }

    /// Whether a kept line lost its end.
    pub const fn shortened(&self) -> bool {
        self.shortened
    }
}

/// Reads unified diff text line by line.
struct Reader<'a> {
    rest: std::iter::Peekable<std::str::Split<'a, char>>,
    keep: usize,
    lines: Vec<ChangeLine>,
    last_number: u32,
    hidden: usize,
    shortened: bool,
    added: u32,
    removed: u32,
    kept_any: bool,
    /// Whether every hunk so far has the same text on both sides.
    same_text: bool,
}

/// First line and line count of one side of a hunk.
type Span = (u32, u32);

impl<'a> Reader<'a> {
    fn new(text: &'a str, keep: usize) -> Self {
        Self {
            rest: text
                .strip_suffix('\n')
                .unwrap_or(text)
                .split('\n')
                .peekable(),
            keep,
            lines: Vec::new(),
            last_number: 0,
            hidden: 0,
            shortened: false,
            added: 0,
            removed: 0,
            kept_any: false,
            same_text: true,
        }
    }

    /// The two lines that name the file; a deleted one goes by its old path.
    fn files(&mut self) -> Option<&'a str> {
        let old = self.rest.next()?.strip_prefix("--- ")?;
        let new = self.rest.next()?.strip_prefix("+++ ")?;
        new.strip_prefix("b/").or_else(|| old.strip_prefix("a/"))
    }

    /// Reads one hunk; `Some(false)` at the end and `None` when it is malformed.
    fn hunk(&mut self) -> Option<bool> {
        let Some(header) = self.rest.next() else {
            return Some(false);
        };
        let (old, new) = header
            .strip_prefix("@@ -")?
            .strip_suffix(" @@")?
            .split_once(" +")?;
        let ((mut old, mut old_left), (mut new, mut new_left)) = (span(old)?, span(new)?);
        if old_left == 0 && new_left == 0 {
            return None;
        }
        if self.added > 0 || self.removed > 0 {
            self.keep_line(ChangeMark::Gap, 0, "");
        }
        let (mut before, mut after) = (Vec::new(), Vec::new());
        while old_left > 0 || new_left > 0 {
            let line = self.rest.next()?;
            let (mark, text) = line.split_at_checked(1)?;
            let (mark, number) = match mark {
                " " => (ChangeMark::Same, new),
                "+" => (ChangeMark::Added, new),
                "-" => (ChangeMark::Removed, old),
                _ => return None,
            };
            if mark != ChangeMark::Added {
                old_left = old_left.checked_sub(1)?;
                old = old.saturating_add(1);
                before.push(text);
            }
            if mark != ChangeMark::Removed {
                new_left = new_left.checked_sub(1)?;
                new = new.saturating_add(1);
                after.push(text);
            }
            self.added += u32::from(mark == ChangeMark::Added);
            self.removed += u32::from(mark == ChangeMark::Removed);
            self.kept_any |= mark != ChangeMark::Removed;
            self.keep_line(mark, number, text);
        }
        self.same_text &= before == after;
        Some(true)
    }

    fn keep_line(&mut self, mark: ChangeMark, number: u32, text: &str) {
        if self.lines.len() >= self.keep {
            self.hidden += usize::from(mark != ChangeMark::Gap);
            return;
        }
        let text = match text.char_indices().nth(MAX_LINE_CHARS) {
            Some((end, _)) => {
                self.shortened = true;
                let (start, rest) = text.split_at_checked(end).unwrap_or((text, ""));
                let more = crate::chars(rest.chars().count() as u64);
                format!("{start}… {more} more")
            }
            None => text.to_owned(),
        };
        self.last_number = self.last_number.max(number);
        self.lines.push(ChangeLine { mark, number, text });
    }

    const fn effect(&self) -> Effect {
        if self.removed > 0 && !self.kept_any {
            Effect::Empties
        } else if self.added > 0 && self.same_text {
            Effect::LineBreaks
        } else {
            Effect::Lines
        }
    }
}

fn span(text: &str) -> Option<Span> {
    let (start, len) = text.split_once(',')?;
    Some((start.parse().ok()?, len.parse().ok()?))
}

fn lines(count: u32) -> String {
    crate::plural(u64::from(count), "line", "lines")
}

fn empties(removed: u32) -> String {
    match removed {
        1 => "Removes the only line and leaves the file empty".to_owned(),
        _ => format!("Removes all {} and leaves the file empty", lines(removed)),
    }
}

/// What a change does, as far as its summary tells.
pub fn change_headline(summary: &DiffSummaryView) -> String {
    let new = summary
        .files
        .first()
        .is_some_and(|file| file.change == FileChange::Added);
    match (new, summary.insertions, summary.deletions) {
        (true, 0, _) => "New empty file".to_owned(),
        (true, added, _) => format!("New file with {}", lines(added)),
        (false, 0, 0) => "The file already has this text".to_owned(),
        (false, added, 0) => format!("Adds {}", lines(added)),
        (false, 0, removed) => format!("Removes {}", lines(removed)),
        (false, added, removed) => format!("Adds {}, removes {removed}", lines(added)),
    }
}

/// The path a change names, for a card that has not read the diff; long ones are elided.
pub fn change_path(summary: &DiffSummaryView) -> &str {
    summary.files.first().map_or("", |file| file.path.as_str())
}

/// While the stored diff of an approval is read.
pub const fn reading_change() -> &'static str {
    "Reading the change…"
}

/// A stored diff that could not be read or does not add up.
pub const fn change_unreadable() -> &'static str {
    "The change could not be read"
}

/// Why an approval of `tool` has no diff; `None` for a tool that never proposes one.
pub fn change_missing(tool: &str, diff: Option<&DiffSummaryView>) -> Option<&'static str> {
    let write = crate::tool_kind(tool) == ToolKind::Write;
    (write && diff.is_none()).then_some("The change is too large to compare")
}

/// `why` there is no diff, and that the new text is shown in its place.
pub fn new_text_instead(why: &str, empty: bool) -> String {
    if empty {
        format!("{why}. It leaves the file empty.")
    } else {
        format!("{why}. This is the new text.")
    }
}

/// How much of a long change a card shows.
pub fn change_cut(change: &ProposedChange) -> Option<String> {
    let shown = lines(u32::try_from(change.lines.len()).unwrap_or(u32::MAX));
    match (change.hidden, change.shortened) {
        (0, false) => None,
        (0, true) => Some("Long lines are cut".to_owned()),
        _ => Some(format!("Showing the first {shown}")),
    }
}
