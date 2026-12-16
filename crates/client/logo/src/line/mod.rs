//! The terminal line. Resting frames and sequences draw through the same type.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::frame::{CursorShape, Frame};
use crate::scene::{Prompt, Scene, Sign};
use crate::state::{Activity, Failure, Link};
use crate::units::{Cells, Motion};

pub(crate) use ask::{AskLine, Reply};
pub(crate) use prompt::{CursorAt, PromptLine};

mod ask;
mod prompt;

/// The product name; never shortened.
pub(crate) const NAME: &str = "hn-code";

/// What is on the line right now.
#[derive(Clone, Debug)]
pub(crate) enum Line {
    Prompt(PromptLine),
    Ask(AskLine),
    Output(&'static str),
    Blank,
}

impl Line {
    /// The line at rest for `scene`.
    pub(crate) fn resting(scene: &Scene, cells: Cells) -> Self {
        let prompt = |parts: &Prompt, link, failure, activity: Activity| {
            let shape = match (link, activity) {
                (Link::Down, _) => CursorShape::Hollow,
                (Link::Up, Activity::Working) => CursorShape::Blinking,
                (Link::Up, Activity::Idle) => CursorShape::Block,
            };
            let mut line = PromptLine::new(*parts, link, failure, shape);
            line.resting_flag(cells).clone_into(&mut line.flag);
            Self::Prompt(line)
        };
        match scene {
            Scene::Disconnected(parts) => prompt(parts, Link::Down, Failure::Clear, Activity::Idle),
            Scene::Asking(question) => Self::Ask(AskLine::new(question, cells)),
            Scene::Failed(parts, activity) => prompt(parts, Link::Up, Failure::Unseen, *activity),
            Scene::Working(parts) => prompt(parts, Link::Up, Failure::Clear, Activity::Working),
            Scene::Ready(parts) => prompt(parts, Link::Up, Failure::Clear, Activity::Idle),
        }
    }

    /// Draws the line into `cells`.
    pub(crate) fn paint(&self, cells: Cells) -> Frame {
        match self {
            Self::Prompt(line) => line.paint(cells),
            Self::Ask(line) => line.paint(cells),
            Self::Output(text) => {
                let mut frame = Frame::default();
                frame.push(*text, crate::frame::Tone::Dim);
                frame
            }
            Self::Blank => Frame::default(),
        }
    }
}

/// The resting frame of `scene`: the same scene and width always give the same frame.
pub fn frame(scene: &Scene, cells: Cells) -> Frame {
    Line::resting(scene, cells).paint(cells)
}

/// [`frame`], with the working blink replaced by an underline when motion is reduced.
pub fn resting(scene: &Scene, cells: Cells, motion: Motion) -> Frame {
    let mut frame = frame(scene, cells);
    if motion == Motion::Reduced
        && let Some(cursor) = &mut frame.cursor
        && cursor.shape == CursorShape::Blinking
    {
        cursor.shape = CursorShape::Underline;
    }
    frame
}

/// The sign's glyph.
pub(crate) const fn sign_text(sign: Sign) -> &'static str {
    match sign {
        Sign::Shell => "›",
        Sign::Root => "#",
    }
}
