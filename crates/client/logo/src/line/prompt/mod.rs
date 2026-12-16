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

/// Whether `^C` shows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Caret {
    Hidden,
    Shown,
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
    pub(crate) caret: Caret,
    pub(crate) failure: Failure,
    pub(crate) link: Link,
    pub(crate) cursor: CursorAt,
    pub(crate) shape: CursorShape,
}

/// A mode's flag, longest form first.
const fn flag_forms(mode: Mode) -> &'static [&'static str] {
    match mode {
        Mode::Agent => &[],
        Mode::Plan => &["--plan", "-p"],
        Mode::ReadOnly => &["--read-only", "--ro", "-r"],
    }
}

impl PromptLine {
    pub(crate) fn new(parts: Prompt, link: Link, failure: Failure, shape: CursorShape) -> Self {
        Self {
            sign: parts.sign,
            front: String::new(),
            name: NAME.to_owned(),
            mode: parts.mode,
            flag: String::new(),
            caret: Caret::Hidden,
            failure,
            link,
            cursor: CursorAt::End,
            shape,
        }
    }

    /// Sets the longest resting flag that fits, or none.
    pub(crate) fn rest_flag(&mut self, cells: Cells) {
        for form in flag_forms(self.mode) {
            (*form).clone_into(&mut self.flag);
            if self.full().width() <= cells {
                return;
            }
        }
        self.flag.clear();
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

    /// The whole line, or without its flag, whichever fits first.
    pub(crate) fn fitted(&self, cells: Cells) -> Option<Frame> {
        let fits = |frame: &Frame| frame.width() <= cells;
        Some(self.full()).filter(fits).or_else(|| {
            let bare = Self {
                flag: String::new(),
                ..self.clone()
            };
            Some(bare.full()).filter(fits)
        })
    }

    fn full(&self) -> Frame {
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
        if self.caret == Caret::Shown {
            frame.push("^C", text);
        }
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
    pub(crate) fn collapsed(&self) -> Frame {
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
