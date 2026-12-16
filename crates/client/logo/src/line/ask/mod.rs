//! A program's line: the question owns the row until it is answered.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::event::Answer;
use crate::frame::{Cursor, CursorShape, Frame, Tone};
use crate::question::Question;
use crate::units::Cells;

/// What follows the question.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Reply {
    /// `[y/N]`, waiting.
    Waiting,
    /// The blink's off phase.
    Dark,
    /// The real answer, echoed after `[y/N]`.
    Echo(Answer),
}

#[derive(Clone, Debug)]
pub(crate) struct AskLine {
    /// The question, as typed so far.
    pub(crate) question: String,
    pub(crate) reply: Reply,
}

const HINT: &str = "[y/N]";
const HINT_DARK: &str = "     ";

const fn typed(answer: Answer) -> &'static str {
    match answer {
        Answer::Yes => "y",
        Answer::No => "n",
    }
}

impl AskLine {
    pub(crate) fn new(question: &Question, cells: Cells) -> Self {
        Self {
            question: question.text(cells),
            reply: Reply::Waiting,
        }
    }

    /// The hint alone.
    pub(crate) fn collapsed() -> Frame {
        let mut frame = Frame::default();
        frame.push("y/N", Tone::Caution);
        frame
    }

    pub(crate) fn fitted(&self, cells: Cells) -> Option<Frame> {
        let mut frame = Frame::default();
        frame.push(self.question.clone(), Tone::Text);
        frame.push(" ", Tone::Text);
        match self.reply {
            Reply::Waiting => frame.push(HINT, Tone::Caution),
            Reply::Dark => frame.push(HINT_DARK, Tone::Caution),
            Reply::Echo(answer) => {
                let answer = typed(answer);
                // The echo replaces the hint when both do not fit with the cursor.
                let both = usize::from(frame.text_width()) + HINT.len() + answer.len() + 2;
                if both <= usize::from(cells.get()) {
                    frame.push(HINT, Tone::Caution);
                    frame.push(" ", Tone::Text);
                }
                frame.push(answer, Tone::Text);
            }
        }
        frame.cursor = Some(Cursor {
            column: frame.text_width(),
            shape: CursorShape::Block,
        });
        Some(frame).filter(|frame| frame.width() <= cells)
    }
}
