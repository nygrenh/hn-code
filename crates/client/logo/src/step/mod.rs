//! The closed set of things a sequence can do. A sequence is a list of these.
use crate::prelude::*;

use crate::cadence::Pace;
use crate::event::Answer;
use crate::text::OutputLine;
use crate::timeline::Effect;

/// How a question appears.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Arrival {
    /// Printed whole: the program wrote it.
    Printed,
    /// Typed at an even machine pace.
    Machine,
}

/// The accent on landing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Flourish {
    Plain,
    Bell,
    /// The sign flashes inverted.
    Stamp,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Step {
    /// Holds the line as it is.
    Wait(Duration),
    /// The line inverts for a moment.
    Bell,
    /// An empty screen, as after `^L`.
    Blank(Duration),
    /// A screen effect over the line.
    Fx(Effect, Duration),
    /// Enter: the line leaves and the next one slides in.
    Feed,
    /// Empties the typed words.
    Clear,
    /// Types at the end.
    Type(&'static str, Pace),
    /// Types the flag of the landing mode.
    TypeFlag(Pace),
    /// Backspaces the flag.
    EraseFlag,
    /// Ctrl-A: the cursor moves before the name.
    Home,
    /// Types ahead of the name.
    Front(&'static str, Pace),
    /// Backspaces what was typed ahead down to this many characters.
    EraseFront(usize),
    /// `^C` at the cursor.
    Caret,
    /// Replaces the line with printed output.
    Print(OutputLine, Duration),
    /// Shows the landing question and blinks its hint.
    Question(Arrival),
    /// Echoes the real answer on the question line.
    Echo(Answer),
    /// The name decrypts into place.
    Scramble,
}

/// A sequence: what happens, then how it lands.
#[derive(Clone, Debug)]
pub(crate) struct Script {
    pub(crate) steps: Vec<Step>,
    pub(crate) flourish: Flourish,
}

impl From<Vec<Step>> for Script {
    fn from(steps: Vec<Step>) -> Self {
        Self {
            steps,
            flourish: Flourish::Plain,
        }
    }
}
