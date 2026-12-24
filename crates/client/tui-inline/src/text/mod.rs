//! Sanitising, measuring and wrapping text into terminal rows.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module defines the prelude's row types"
)]
use crate::prelude::*;

use unicode_width::UnicodeWidthChar;

/// Columns a tab expands to.
const TAB: &str = "    ";

/// How a row is drawn.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum RowStyle {
    /// Default attributes.
    #[default]
    Plain,
    /// Faint, for thinking, markers and footers.
    Dim,
    /// Bold.
    Bold,
    /// Accent colour, for user messages.
    Accent,
    /// Green, for an added line, which also has a sign.
    Added,
    /// Red, for a removed line, which also has a sign.
    Removed,
}

impl RowStyle {
    /// SGR prefix; the row ends with a reset when this is non-empty.
    pub(crate) const fn sgr(self) -> &'static str {
        match self {
            Self::Plain => "",
            Self::Dim => "\x1b[2m",
            Self::Bold => "\x1b[1m",
            Self::Accent => "\x1b[36m",
            Self::Added => "\x1b[32m",
            Self::Removed => "\x1b[31m",
        }
    }
}

/// One terminal row: sanitised text no wider than the width it was laid out for.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct Row {
    text: String,
    style: RowStyle,
}

impl Row {
    /// A row from text that is already sanitised and fits its width.
    pub(crate) const fn from_sanitized(text: String, style: RowStyle) -> Self {
        Self { text, style }
    }

    /// An empty row.
    pub(crate) const fn blank() -> Self {
        Self {
            text: String::new(),
            style: RowStyle::Plain,
        }
    }

    /// One row of `text`, sanitised and cut to `width` columns.
    pub fn truncated(text: &str, style: RowStyle, width: WrapWidth) -> Self {
        let clean = sanitize(text.split('\n').next().unwrap_or_default());
        let text = match width.columns() {
            Some(columns) => cut_to_width(&clean, columns),
            None => clean,
        };
        Self { text, style }
    }

    /// The text, without escape sequences.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The style.
    pub const fn style(&self) -> RowStyle {
        self.style
    }

    /// Display width in columns.
    pub fn width(&self) -> usize {
        display_width(&self.text)
    }
}

/// The width rows are wrapped to.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum WrapWidth {
    /// Wrap at this many columns; zero is treated as one.
    Columns(u16),
    /// Never wrap, for plain non-terminal output.
    Unbounded,
}

impl WrapWidth {
    /// Column count, or `None` when unbounded.
    pub(crate) fn columns(self) -> Option<usize> {
        match self {
            Self::Columns(columns) => Some(usize::from(columns.max(1))),
            Self::Unbounded => None,
        }
    }

    /// The width left after a prefix of `prefix` columns, keeping at least one.
    pub(crate) fn shrink(self, prefix: usize) -> Self {
        match self {
            Self::Columns(columns) => {
                let left = usize::from(columns.max(1)).saturating_sub(prefix).max(1);
                Self::Columns(u16::try_from(left).unwrap_or(u16::MAX))
            }
            Self::Unbounded => Self::Unbounded,
        }
    }
}

/// Removes everything a terminal would interpret: control characters other
/// than newline, escape sequences and bidi overrides. Tabs become spaces.
pub fn sanitize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\n' => out.push('\n'),
            '\t' => out.push_str(TAB),
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {}
            ch if ch.is_control() => {}
            ch => out.push(ch),
        }
    }
    out
}

/// Display width of sanitised text in columns.
pub(crate) fn display_width(text: &str) -> usize {
    text.chars().map(|ch| ch.width().unwrap_or(0)).sum()
}

/// Wraps text into rows: one or more per source line, a trailing newline adds
/// none, and empty text has no rows. Lines wrap at spaces when possible.
pub fn wrap(text: &str, width: WrapWidth) -> Vec<String> {
    let clean = sanitize(text);
    let body = clean.strip_suffix('\n').unwrap_or(&clean);
    if clean.is_empty() {
        return Vec::new();
    }
    let mut rows = Vec::new();
    for line in body.split('\n') {
        match width.columns() {
            Some(columns) => wrap_line(line, columns, &mut rows),
            None => rows.push(line.to_owned()),
        }
    }
    rows
}

/// Wraps rows of `text` and styles them.
pub(crate) fn wrap_rows(text: &str, width: WrapWidth, style: RowStyle) -> Vec<Row> {
    wrap(text, width)
        .into_iter()
        .map(|text| Row::from_sanitized(text, style))
        .collect()
}

/// Rows of `text` with `first` before the first row and `rest` before later
/// ones; prefixes are dropped when the width cannot hold them.
pub(crate) fn prefixed_rows(
    text: &str,
    width: WrapWidth,
    style: RowStyle,
    (first, rest): (&str, &str),
) -> Vec<Row> {
    let prefix = display_width(first).max(display_width(rest));
    let fits = width.columns().is_none_or(|columns| columns > prefix);
    let inner = if fits { width.shrink(prefix) } else { width };
    let mut rows = wrap(text, inner);
    if rows.is_empty() {
        rows.push(String::new());
    }
    rows.into_iter()
        .enumerate()
        .map(|(index, row)| {
            let text = match (fits, index) {
                (false, _) => row,
                (true, 0) => format!("{first}{row}"),
                (true, _) => format!("{rest}{row}"),
            };
            Row::from_sanitized(text, style)
        })
        .collect()
}

/// Cuts sanitised single-line text to `columns`.
pub(crate) fn cut_to_width(text: &str, columns: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let width = ch.width().unwrap_or(0);
        if used + width > columns {
            break;
        }
        out.push(ch);
        used += width;
    }
    out
}

/// Greedy word wrap of one sanitised line; a character wider than the row
/// becomes `?` so no row overflows.
fn wrap_line(line: &str, columns: usize, rows: &mut Vec<String>) {
    let mut row = String::new();
    let mut used = 0;
    // Byte index just after the last space in `row`, and the width up to it.
    let mut space: Option<(usize, usize)> = None;
    for ch in line.chars() {
        let mut width = ch.width().unwrap_or(0);
        let ch = if width > columns {
            width = 1;
            '?'
        } else {
            ch
        };
        if used + width > columns {
            if ch == ' ' {
                rows.push(std::mem::take(&mut row));
                used = 0;
                space = None;
                continue;
            }
            match space.take() {
                Some((at, before)) if at < row.len() => {
                    let rest = row.split_off(at);
                    rows.push(row.trim_end_matches(' ').to_owned());
                    row = rest;
                    used -= before;
                }
                _ => {}
            }
            if used + width > columns {
                rows.push(std::mem::take(&mut row).trim_end_matches(' ').to_owned());
                used = 0;
            }
        }
        row.push(ch);
        used += width;
        if ch == ' ' {
            space = Some((row.len(), used));
        }
    }
    rows.push(row);
}
