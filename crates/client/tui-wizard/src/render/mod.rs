//! Turning wizard state into styled rows.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::Wizard;
use crate::terminal::TermSize;
use crate::wizard::Mode;

mod hints;
mod text;
mod widgets;

/// How a span is drawn.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum Style {
    /// Default attributes.
    #[default]
    Plain,
    /// Bold.
    Bold,
    /// Faint, for hints and descriptions.
    Dim,
    /// Accent colour, for the selection.
    Accent,
    /// Red, for validation and failure messages.
    Error,
    /// Green, for finished work.
    Success,
}

impl Style {
    /// SGR parameters; empty for plain text.
    pub(crate) const fn sgr(self) -> &'static str {
        match self {
            Self::Plain => "",
            Self::Bold => "1",
            Self::Dim => "2",
            Self::Accent => "1;36",
            Self::Error => "31",
            Self::Success => "32",
        }
    }
}

/// A run of text in one style; control characters are replaced by spaces.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Span {
    text: String,
    style: Style,
}

impl Span {
    /// A span of `text`.
    pub fn new(text: &str, style: Style) -> Self {
        Self {
            text: text
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect(),
            style,
        }
    }

    /// The text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The style.
    pub const fn style(&self) -> Style {
        self.style
    }
}

/// One screen row.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Line {
    spans: Vec<Span>,
}

impl Line {
    /// An empty row.
    pub const fn blank() -> Self {
        Self { spans: Vec::new() }
    }

    /// A row of plain text.
    pub fn plain(text: &str) -> Self {
        Self::styled(text, Style::Plain)
    }

    /// A row in one style.
    pub fn styled(text: &str, style: Style) -> Self {
        Self::blank().with(text, style)
    }

    /// Appends a span.
    #[must_use]
    pub fn with(mut self, text: &str, style: Style) -> Self {
        self.spans.push(Span::new(text, style));
        self
    }

    /// The spans left to right.
    pub fn spans(&self) -> &[Span] {
        &self.spans
    }

    /// The row's text without styling.
    pub fn text(&self) -> String {
        self.spans.iter().map(Span::text).collect()
    }
}

/// A full screen: one line per row plus the cursor, if a field has focus.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Frame {
    lines: Vec<Line>,
    cursor: Option<(u16, u16)>,
}

impl Frame {
    /// The rows from the top.
    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    /// Cursor as (column, row), zero-based; `None` hides the cursor.
    pub const fn cursor(&self) -> Option<(u16, u16)> {
        self.cursor
    }
}

/// Lays `wizard` out for a terminal of `size`.
///
/// Header "Title · Step N of M" on top, key hints on the bottom row, the
/// current step between. Content that does not fit is cut at the bottom; lists
/// scroll to keep the selection visible.
pub fn render(wizard: &Wizard, size: TermSize) -> Frame {
    let cols = usize::from(size.cols());
    let rows = usize::from(size.rows());
    let mut header = Line::styled(&wizard.title, Style::Bold);
    if let Some((number, total)) = wizard.position() {
        let text = if wizard.total_known() {
            format!(" \u{b7} Step {number} of {total}")
        } else {
            format!(" \u{b7} Step {number}")
        };
        header = header.with(&text, Style::Dim);
    }
    let mut lines = vec![header, Line::blank()];
    let body_rows = rows.saturating_sub(3).max(1);
    let (body, cursor) = if wizard.mode == Mode::ConfirmCancel {
        (cancel_lines(wizard, cols), None)
    } else {
        widgets::body(wizard, cols, body_rows)
    };
    lines.extend(body.into_iter().take(body_rows));
    while lines.len() + 1 < rows {
        lines.push(Line::blank());
    }
    lines.push(Line::styled(&hints::hints(wizard), Style::Dim));
    lines.truncate(rows);
    let cursor = cursor.and_then(|(col, row)| {
        let row = u16::try_from(row + 2).ok()?;
        (row + 1 < size.rows()).then(|| (u16::try_from(col).unwrap_or(0).min(size.cols() - 1), row))
    });
    Frame { lines, cursor }
}

fn cancel_lines(wizard: &Wizard, cols: usize) -> Vec<Line> {
    let mut lines = vec![Line::styled("Cancel this setup?", Style::Bold)];
    if !wizard.cancel_note.is_empty() {
        lines.extend(text::wrapped_lines(
            &wizard.cancel_note,
            cols,
            0,
            Style::Plain,
        ));
    }
    lines.push(Line::blank());
    lines.push(Line::plain("Press y to cancel, or n to keep going."));
    lines
}
