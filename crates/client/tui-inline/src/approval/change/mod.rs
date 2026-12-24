//! The diff in an approval prompt: a few rows at a time, moved with the keys.
use crate::prelude::*;

use std::sync::Arc;

use client_present::{ChangeLine, ChangeMark, ProposedChange, change_headline, change_path};
use client_state::view::DiffSummaryView;

use crate::composer::ComposerKey;
use crate::text::prefixed_rows;

/// Rows of a diff shown at once; the rest is reached with the keys.
const MAX_ROWS: usize = 20;
/// Rows one press of the space bar moves.
const LEAP: isize = 10;

/// How much of a proposed change the prompt holds.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ChangeState {
    /// Its stored diff is being read.
    Reading,
    /// The diff.
    Ready(Arc<ProposedChange>),
    /// The diff could not be read; the arguments are shown instead.
    Unreadable,
}

/// The change a request proposes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Proposal {
    path: String,
    headline: String,
    pub(super) state: ChangeState,
}

impl Proposal {
    pub(super) fn new(summary: &DiffSummaryView) -> Self {
        Self {
            path: change_path(summary).to_owned(),
            headline: change_headline(summary),
            state: ChangeState::Reading,
        }
    }

    pub(super) fn path(&self) -> &str {
        self.diff().map_or(&self.path, ProposedChange::path)
    }

    pub(super) fn headline(&self) -> &str {
        self.diff().map_or(&self.headline, ProposedChange::headline)
    }

    /// Whether the prompt shows this instead of the arguments.
    pub(super) const fn is_shown(&self) -> bool {
        !matches!(self.state, ChangeState::Unreadable)
    }

    pub(super) fn diff(&self) -> Option<&ProposedChange> {
        match &self.state {
            ChangeState::Ready(diff) => Some(diff),
            ChangeState::Reading | ChangeState::Unreadable => None,
        }
    }
}

/// A row of the diff: a line and one of the rows it wraps to.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
struct Place {
    line: usize,
    row: usize,
}

/// The first row on screen, and how far the keys want it to move before the next draw.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Scroll {
    top: Place,
    by: isize,
}

impl Scroll {
    pub(super) const START: Self = Self {
        top: Place { line: 0, row: 0 },
        by: 0,
    };

    /// Takes a key that moves the diff; `false` for any other.
    pub(super) const fn apply(&mut self, key: &ComposerKey) -> bool {
        let by = match key {
            ComposerKey::Up => -1,
            ComposerKey::Down => 1,
            ComposerKey::Char(' ') => LEAP,
            ComposerKey::Home => {
                *self = Self::START;
                0
            }
            ComposerKey::End => {
                *self = Self {
                    top: Place {
                        line: usize::MAX,
                        row: 0,
                    },
                    by: 0,
                };
                0
            }
            _ => return false,
        };
        self.by = self.by.saturating_add(by);
        true
    }

    /// Moves to the wanted row, no further than where the last rows fill `room`.
    pub(super) fn settle(&mut self, diff: &ProposedChange, width: WrapWidth, room: usize) {
        let pager = Pager::new(diff, width);
        let last = pager.last_top(room.min(MAX_ROWS));
        let mut top = self.top.min(last);
        for _ in 0..self.by.unsigned_abs().min(diff.lines().len().max(MAX_ROWS)) {
            top = if self.by < 0 {
                pager.before(top)
            } else {
                pager.after(top)
            };
        }
        *self = Self {
            top: top.min(last),
            by: 0,
        };
    }
}

/// The rows of `diff` that fit `room`, with where they are when not all of them do.
pub(super) fn rows(
    diff: &ProposedChange,
    scroll: Scroll,
    width: WrapWidth,
    room: usize,
) -> Vec<Row> {
    let pager = Pager::new(diff, width);
    let all = pager.rows(Place::default(), room.min(MAX_ROWS).saturating_add(1));
    if all.len() <= room.min(MAX_ROWS) {
        return all;
    }
    let total = diff.lines().len();
    let shown = room.saturating_sub(1).min(MAX_ROWS);
    let place = |text: String| Row::truncated(&format!("  {text}"), RowStyle::Dim, width);
    if shown == 0 {
        let text = format!("{total} lines of changes; enlarge the terminal to read them");
        return if room == 0 {
            Vec::new()
        } else {
            vec![place(text)]
        };
    }
    let mut rows = pager.rows(scroll.top, shown);
    let end = pager.line_at(scroll.top, rows.len());
    rows.push(place(format!(
        "lines {} to {end} of {total}; ↑ ↓ or Space to move",
        scroll.top.line + 1,
    )));
    rows
}

/// Lays out lines only as far as they are asked for.
struct Pager<'a> {
    lines: &'a [ChangeLine],
    digits: usize,
    width: WrapWidth,
}

impl<'a> Pager<'a> {
    fn new(diff: &'a ProposedChange, width: WrapWidth) -> Self {
        Self {
            lines: diff.lines(),
            digits: diff.last_number().to_string().len(),
            width,
        }
    }

    fn line(&self, at: usize) -> Vec<Row> {
        let Some(line) = self.lines.get(at) else {
            return Vec::new();
        };
        let digits = self.digits;
        let (sign, style) = match line.mark {
            ChangeMark::Gap => {
                return vec![Row::truncated(
                    &format!("  {:>digits$}", "⋯"),
                    RowStyle::Dim,
                    self.width,
                )];
            }
            ChangeMark::Same => (' ', RowStyle::Dim),
            ChangeMark::Added => ('+', RowStyle::Added),
            ChangeMark::Removed => ('−', RowStyle::Removed),
        };
        let first = format!("  {:>digits$} {sign} ", line.number);
        let rest = " ".repeat(digits + 5);
        prefixed_rows(&line.text, self.width, style, (&first, &rest))
    }

    /// At most `room` rows from `top` on.
    fn rows(&self, top: Place, room: usize) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut skip = top.row;
        for at in top.line..self.lines.len() {
            if rows.len() >= room {
                break;
            }
            rows.extend(self.line(at).into_iter().skip(skip));
            skip = 0;
        }
        rows.truncate(room);
        rows
    }

    /// The 1-based line that is `shown` rows after `top`.
    fn line_at(&self, top: Place, shown: usize) -> usize {
        let mut place = top;
        for _ in 1..shown {
            place = self.after(place);
        }
        place.line.saturating_add(1)
    }

    fn after(&self, at: Place) -> Place {
        if at.row.saturating_add(1) < self.line(at.line).len() {
            return Place {
                row: at.row + 1,
                ..at
            };
        }
        Place {
            line: at.line.saturating_add(1),
            row: 0,
        }
    }

    fn before(&self, at: Place) -> Place {
        if at.row > 0 {
            return Place {
                row: at.row - 1,
                ..at
            };
        }
        let Some(line) = at.line.checked_sub(1) else {
            return at;
        };
        Place {
            line,
            row: self.line(line).len().saturating_sub(1),
        }
    }

    /// The place from which the last rows fill `room`.
    fn last_top(&self, room: usize) -> Place {
        let mut top = Place {
            line: self.lines.len(),
            row: 0,
        };
        for _ in 0..room {
            top = self.before(top);
        }
        top
    }
}
