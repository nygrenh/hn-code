//! What is visible: the state after precedence, so hidden facts cannot be drawn.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::question::{Phrasing, Question};
use crate::state::{Activity, Failure, Link, Mode, State, Trust};

/// The prompt sign.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sign {
    /// `›`.
    Shell,
    /// `#`: root mode.
    Root,
}

impl From<Trust> for Sign {
    fn from(trust: Trust) -> Self {
        match trust {
            Trust::Ask => Self::Shell,
            Trust::Root => Self::Root,
        }
    }
}

/// The parts of a prompt line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Prompt {
    /// Sign.
    pub sign: Sign,
    /// Mode, shown as a flag.
    pub mode: Mode,
}

/// One visible line: disconnected, question, failure, working, then idle.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Scene {
    /// Not connected: muted and still.
    Disconnected(Prompt),
    /// A program waits for an answer and owns the line.
    Asking(Question),
    /// A failed turn is unseen; work may go on behind it.
    Failed(Prompt, Activity),
    /// Something runs.
    Working(Prompt),
    /// Ready.
    Ready(Prompt),
}

impl Scene {
    /// The scene of `state`; `phrasing` words a pending question.
    pub fn new(state: &State, phrasing: Phrasing) -> Self {
        let prompt = Prompt {
            sign: state.trust.into(),
            mode: state.mode,
        };
        match (state.link, &state.pending, state.failure, state.activity) {
            (Link::Down, ..) => Self::Disconnected(prompt),
            (Link::Up, Some(pending), ..) => Self::Asking(Question {
                action: pending.action.clone(),
                phrasing,
            }),
            (Link::Up, None, Failure::Unseen, activity) => Self::Failed(prompt, activity),
            (Link::Up, None, Failure::Clear, Activity::Working) => Self::Working(prompt),
            (Link::Up, None, Failure::Clear, Activity::Idle) => Self::Ready(prompt),
        }
    }
}
