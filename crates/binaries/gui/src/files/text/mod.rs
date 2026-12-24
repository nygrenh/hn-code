//! A file's text cut into rows that fit the window.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::view::ScratchContents;
use unicode_width::UnicodeWidthChar;

/// Columns between tab stops.
const TAB: usize = 4;
/// Columns between a line number and its text.
const GAP: usize = 2;
/// Text columns at least, however narrow the window is.
pub(crate) const NARROWEST: usize = 16;

/// One row: a line, or a part of a line that is too long for one row.
#[derive(Clone, Copy, Debug)]
struct Row {
    start: usize,
    end: usize,
    /// The line it starts; `None` when it goes on with the line above.
    line: Option<usize>,
}

/// A file laid out for a width. Making one takes long, so it happens off the UI thread.
#[derive(Debug)]
pub(crate) struct FileText {
    contents: Arc<ScratchContents>,
    columns: usize,
    /// Digits of the largest line number.
    digits: usize,
    /// `None` when the file is not text.
    rows: Option<Vec<Row>>,
}

impl FileText {
    /// Lays `contents` out in rows of `columns`, line numbers included.
    pub(crate) fn new(contents: Arc<ScratchContents>, columns: usize) -> Self {
        let Some(text) = client_present::scratch_text(&contents) else {
            return Self {
                contents,
                columns,
                digits: 0,
                rows: None,
            };
        };
        let digits = digits(text.lines().count());
        let room = columns.saturating_sub(digits + GAP).max(NARROWEST);
        let mut rows = Vec::new();
        let mut start = 0;
        for (index, line) in text.split_inclusive('\n').enumerate() {
            let shown = line.strip_suffix('\n').unwrap_or(line);
            let shown = shown.strip_suffix('\r').unwrap_or(shown);
            break_line(shown, start, index + 1, room, &mut rows);
            start += line.len();
        }
        Self {
            columns,
            digits,
            rows: Some(rows),
            contents,
        }
    }

    pub(crate) const fn is_binary(&self) -> bool {
        self.rows.is_none()
    }

    pub(crate) fn len(&self) -> usize {
        self.rows.as_ref().map_or(0, Vec::len)
    }

    /// Whether this is `contents` laid out for `columns`.
    pub(super) fn is_of(&self, contents: &Arc<ScratchContents>, columns: usize) -> bool {
        self.columns == columns && Arc::ptr_eq(&self.contents, contents)
    }

    /// Row `at`: its line number, padded to the width of all, and its text.
    pub(crate) fn row(&self, at: usize) -> Option<(String, String)> {
        let row = self.rows.as_ref()?.get(at)?;
        let text = self.contents.text()?.get(row.start..row.end)?;
        let number = row.line.map(|line| line.to_string()).unwrap_or_default();
        let width = self.digits;
        Some((format!("{number:>width$}{:GAP$}", ""), shown(text)))
    }
}

fn digits(number: usize) -> usize {
    number.max(1).to_string().len()
}

/// Columns that `ch` takes at `column`.
fn columns(ch: char, column: usize) -> usize {
    if ch == '\t' {
        TAB - column % TAB
    } else if client_present::hidden(ch) {
        ch.escape_default().count()
    } else {
        ch.width().unwrap_or(0)
    }
}

fn break_line(line: &str, start: usize, number: usize, room: usize, rows: &mut Vec<Row>) {
    let mut row = Row {
        start,
        end: start,
        line: Some(number),
    };
    let mut used = 0;
    for (at, ch) in line.char_indices() {
        let mut wide = columns(ch, used);
        if used + wide > room && used > 0 {
            row.end = start + at;
            rows.push(row);
            row = Row {
                start: start + at,
                end: start + at,
                line: None,
            };
            used = 0;
            wide = columns(ch, 0);
        }
        used += wide;
    }
    row.end = start + line.len();
    rows.push(row);
}

/// A row's text with tabs as spaces and hidden characters written out.
fn shown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut used = 0;
    for ch in text.chars() {
        let wide = columns(ch, used);
        if ch == '\t' {
            out.extend(std::iter::repeat_n(' ', wide));
        } else if client_present::hidden(ch) {
            out.extend(ch.escape_default());
        } else {
            out.push(ch);
        }
        used += wide;
    }
    out
}
