//! A turn's likely height before it is laid out, counted off the UI thread.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{BlockKind, BlockState, TranscriptEntry, TurnView};

use crate::theme::{Control, GLYPH_ADVANCE, Type};
use crate::ui::{Ctx, Spacing};

use super::content_text;

/// Rows an approval card is about as tall as.
const CARD_ROWS: u32 = 5;

/// What a turn holds, in units a width turns into a height.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Estimate {
    /// Prose lines before wrapping, and their characters.
    lines: u32,
    chars: u32,
    code_lines: u32,
    code_blocks: u32,
    /// Messages and collapsed rows.
    rows: u32,
    messages: u32,
}

impl Estimate {
    pub(crate) fn of(turn: &TurnView) -> Self {
        // The footer is one more row.
        // A waiting script shows a few cards, each as tall as several rows.
        let cards = turn
            .live_children
            .values()
            .filter(|call| call.approval.as_ref().is_some_and(|a| a.is_pending()))
            .take(crate::approvals::MAX_SHOWN)
            .count();
        let mut out = Self {
            rows: 1
                + u32::from(turn.plan.is_some())
                + CARD_ROWS * u32::try_from(cards).unwrap_or(u32::MAX),
            ..Self::default()
        };
        for entry in &turn.entries {
            match entry {
                TranscriptEntry::User(message) => {
                    out.messages = out.messages.saturating_add(1);
                    out.text(content_text(&message.content).0);
                }
                TranscriptEntry::Block(block) if block.kind != BlockKind::Thinking => {
                    match &block.state {
                        BlockState::Open(open) => out.text(&open.text),
                        BlockState::Completed { content, .. } => out.text(content_text(content).0),
                        BlockState::Aborted { .. } => out.rows = out.rows.saturating_add(1),
                    }
                }
                TranscriptEntry::Block(_) | TranscriptEntry::Tool(_) => {
                    out.rows = out.rows.saturating_add(1);
                }
            }
        }
        out
    }

    fn text(&mut self, text: &str) {
        let mut fenced = false;
        for line in text.lines() {
            if line.trim_start().starts_with("```") {
                fenced = !fenced;
                self.code_blocks = self.code_blocks.saturating_add(u32::from(fenced));
            } else if fenced {
                self.code_lines = self.code_lines.saturating_add(1);
            } else if !line.is_empty() {
                self.lines = self.lines.saturating_add(1);
                let chars = u32::try_from(line.len()).unwrap_or(u32::MAX);
                self.chars = self.chars.saturating_add(chars);
            }
        }
    }

    /// The height in a column `width` wide.
    pub(crate) fn height(self, l: Ctx, width: f32) -> f32 {
        let line = |t: Type| l.text_size(t) * t.style().line;
        let columns = (width / (l.text_size(Type::Prose) * GLYPH_ADVANCE)).max(1.0);
        let count = |n: u32| f32::from(u16::try_from(n).unwrap_or(u16::MAX));
        let wrapped = (count(self.chars) / columns).max(count(self.lines));
        let block = l.control(Control::Md) + l.space(Spacing::Lg);
        wrapped * line(Type::Prose)
            + count(self.code_lines) * line(Type::Code)
            + count(self.code_blocks) * block
            + count(self.rows) * l.control(Control::Md)
            + count(self.messages) * l.space(Spacing::Xl)
    }
}
