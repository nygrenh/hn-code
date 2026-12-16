//! The shell's own line: sign, typed words, name, flag, status and cursor.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::frame::{Cursor, CursorShape, Frame, Tone};
use crate::scene::{Prompt, Sign};
use crate::state::{Failure, Link, Mode};
use crate::units::Cells;

use super::{NAME, sign_text};

/// Where the cursor sits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CursorAt {
    /// After the last character.
    End,
    /// On the name's first letter, as after Ctrl-A.
    Home,
}

#[derive(Clone, Debug)]
pub(crate) struct PromptLine {
    pub(crate) sign: Sign,
    /// Typed ahead of the name.
    pub(crate) front: String,
    pub(crate) name: String,
    pub(crate) mode: Mode,
    /// The mode flag as typed so far, without its leading space.
    pub(crate) flag: String,
    /// `^C`.
    pub(crate) caret: &'static str,
    pub(crate) failure: Failure,
    pub(crate) link: Link,
    pub(crate) cursor: CursorAt,
    pub(crate) shape: CursorShape,
}

/// The longest form of a mode's flag that fits `room` cells with its space.
fn flag_form(mode: Mode, room: usize) -> &'static str {
    let forms: &[&str] = match mode {
        Mode::Agent => &[],
        Mode::Plan => &["--plan", "-p"],
        Mode::ReadOnly => &["--read-only", "--ro", "-r"],
    };
    forms
        .iter()
        .find(|form| form.len() < room)
        .copied()
        .unwrap_or("")
}

impl PromptLine {
    pub(crate) fn new(parts: Prompt, link: Link, failure: Failure, shape: CursorShape) -> Self {
        Self {
            sign: parts.sign,
            front: String::new(),
            name: NAME.to_owned(),
            mode: parts.mode,
            flag: String::new(),
            caret: "",
            failure,
            link,
            cursor: CursorAt::End,
            shape,
        }
    }

    /// The resting flag: what is left once everything that never shrinks is placed.
    pub(crate) fn resting_flag(&self, cells: Cells) -> &'static str {
        let status = match self.failure {
            Failure::Clear => 0,
            Failure::Unseen => " [1]".len(),
        };
        // Sign and space, name, status and the cursor.
        let fixed = "> ".len() + NAME.len() + status + 1;
        flag_form(self.mode, usize::from(cells.get()).saturating_sub(fixed))
    }

    fn tone(&self, tone: Tone) -> Tone {
        match self.link {
            Link::Up => tone,
            Link::Down => Tone::Muted,
        }
    }

    fn sign_tone(&self) -> Tone {
        self.tone(match self.sign {
            Sign::Shell => Tone::Accent,
            Sign::Root => Tone::Root,
        })
    }

    pub(crate) fn paint(&self, cells: Cells) -> Frame {
        if cells.is_collapsed() {
            return self.collapsed();
        }
        let text = self.tone(Tone::Text);
        let mut frame = Frame::default();
        frame.push(sign_text(self.sign), self.sign_tone());
        frame.push(" ", text);
        frame.push(self.front.clone(), text);
        let home = frame.text_width();
        frame.push(self.name.clone(), text);
        if !self.flag.is_empty() {
            frame.push(" ", text);
            frame.push(self.flag.clone(), text);
        }
        frame.push(self.caret, text);
        if self.failure == Failure::Unseen {
            frame.push(" ", text);
            frame.push("[1]", self.tone(Tone::Failure));
        }
        let column = match self.cursor {
            CursorAt::End => frame.text_width(),
            CursorAt::Home => home,
        };
        frame.cursor = Some(Cursor {
            column,
            shape: self.shape,
        });
        frame
    }

    /// Sign and cursor, or sign and `1` for an unseen failure.
    fn collapsed(&self) -> Frame {
        let mut frame = Frame::default();
        frame.push(sign_text(self.sign), self.sign_tone());
        if self.failure == Failure::Unseen {
            frame.push("1", self.tone(Tone::Failure));
        }
        if self.failure == Failure::Clear || self.shape == CursorShape::Blinking {
            frame.cursor = Some(Cursor {
                column: frame.text_width(),
                shape: self.shape,
            });
        }
        frame
    }
}
