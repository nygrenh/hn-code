//! A drawable line: toned spans and an optional cursor. No colours.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::borrow::Cow;

use crate::units::Cells;

/// The role of a span; the host maps it to a colour.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tone {
    /// Ordinary text.
    Text,
    /// The `›` sign.
    Accent,
    /// The `#` sign.
    Root,
    /// `[y/N]`.
    Caution,
    /// `[1]`.
    Failure,
    /// Printed output.
    Dim,
    /// Everything while disconnected.
    Muted,
}

/// A run of one tone.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Span {
    /// Text, one cell per character.
    pub text: Cow<'static, str>,
    /// Role.
    pub tone: Tone,
}

/// The look of the cursor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CursorShape {
    /// A still block.
    Block,
    /// A blinking block: working.
    Blinking,
    /// An outline: not connected.
    Hollow,
    /// A still underline: working, with reduced motion.
    Underline,
}

/// The cursor and the cell it covers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cursor {
    /// Cell from the left.
    pub column: u16,
    /// Shape.
    pub shape: CursorShape,
}

/// One drawn line.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Frame {
    /// Spans from the left.
    pub spans: Vec<Span>,
    /// The cursor, if shown.
    pub cursor: Option<Cursor>,
}

impl Frame {
    pub(crate) fn push(&mut self, text: impl Into<Cow<'static, str>>, tone: Tone) {
        let text = text.into();
        if !text.is_empty() {
            self.spans.push(Span { text, tone });
        }
    }

    /// Cells of text.
    pub(crate) fn text_width(&self) -> u16 {
        let chars: usize = self.spans.iter().map(|s| s.text.chars().count()).sum();
        u16::try_from(chars).unwrap_or(u16::MAX)
    }

    /// Cells used, counting the cursor.
    pub fn width(&self) -> Cells {
        let cursor = self.cursor.map_or(0, |c| c.column.saturating_add(1));
        Cells::new(self.text_width().max(cursor))
    }

    /// The spans' text joined, for tooltips and tests.
    pub fn plain(&self) -> String {
        self.spans.iter().map(|s| s.text.as_ref()).collect()
    }
}
