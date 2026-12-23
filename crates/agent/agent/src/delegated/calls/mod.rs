//! What a script reads about calls of its branch: rows, results and capture facts.
use crate::prelude::*;

use id_base::ToolCallId;
use std::{fmt, time::Duration};

/// Digits of a call id a text for the model shows; also what [`CallIdPrefix::short`] gives.
const SHORT_DIGITS: usize = 8;

/// Most bytes of a subject a [`KeptCall`] displays.
const MAX_SUBJECT_BYTES: usize = 100;

/// Fewest digits that may stand for a call id.
const MIN_DIGITS: usize = 4;

/// The start of a call id, or all of it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CallIdPrefix {
    first: ToolCallId,
    last: ToolCallId,
}

impl CallIdPrefix {
    /// Parses the first hexadecimal digits of an id as it is displayed.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] for fewer than four digits or a text that no id
    /// starts with. No side effects.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let bad = || agent_err!(InvalidRequest, "call id is invalid");
        let mut first = [0_u8; 16];
        let mut last = [0xff_u8; 16];
        let mut digits = 0_usize;
        for (index, found) in text.char_indices() {
            if matches!(index, 8 | 13 | 18 | 23) {
                if found == '-' {
                    continue;
                }
                return Err(bad());
            }
            let digit = found
                .to_digit(16)
                .and_then(|digit| u8::try_from(digit).ok())
                .ok_or_else(bad)?;
            let low = first.get_mut(digits / 2).ok_or_else(bad)?;
            let high = last.get_mut(digits / 2).ok_or_else(bad)?;
            if digits.is_multiple_of(2) {
                *low = digit << 4;
                *high = digit << 4 | 0x0f;
            } else {
                *low |= digit;
                *high = *low;
            }
            digits += 1;
        }
        if digits < MIN_DIGITS {
            return Err(bad());
        }
        Ok(Self {
            first: ToolCallId::from_bytes(first),
            last: ToolCallId::from_bytes(last),
        })
    }

    /// Returns the smallest and the largest id with this start.
    pub const fn range(self) -> (ToolCallId, ToolCallId) {
        (self.first, self.last)
    }

    /// Returns the id when all its digits are given.
    pub fn whole(self) -> Option<ToolCallId> {
        (self.first == self.last).then_some(self.first)
    }

    /// Returns the start of `call` that texts for the model show.
    pub fn short(call: ToolCallId) -> String {
        call.to_string().chars().take(SHORT_DIGITS).collect()
    }
}

/// Which calls of the branch to find; a passive record.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CallQuery {
    /// Only calls with this id. Finds scripts and the asking script's own calls too.
    pub id: Option<CallIdPrefix>,
    /// Only calls this script made.
    pub script: Option<ToolCallId>,
    /// Only calls of this tool; the one way to list scripts.
    pub tool: Option<String>,
    /// Only calls whose subject has this text.
    pub contains: Option<String>,
    /// Most rows to return.
    pub limit: u32,
}

/// How much of a call's output was kept.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CaptureState {
    /// All of it.
    Complete,
    /// A size limit cut it.
    Capped,
    /// The call ended before all of it was captured.
    Incomplete,
    /// None of it, although there was or may have been some.
    Missing,
}

/// Which bytes of a call's output are held; a passive record.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct OutputCapture {
    /// How complete it is.
    pub state: CaptureState,
    /// Where the held bytes begin in the original output.
    pub retained_start: u64,
    /// How many bytes are held.
    pub captured_bytes: u64,
    /// The size of the original output, when known.
    pub original_bytes: Option<u64>,
}

impl OutputCapture {
    /// A capture that holds all `bytes` of an output.
    pub const fn complete(bytes: u64) -> Self {
        Self {
            state: CaptureState::Complete,
            retained_start: 0,
            captured_bytes: bytes,
            original_bytes: Some(bytes),
        }
    }

    /// Whether some of the original output is not held.
    pub const fn is_truncated(&self) -> bool {
        !matches!(self.state, CaptureState::Complete)
    }
}

/// How far a call got.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CallState {
    /// Admitted, not started.
    Requested,
    /// Waits for the user.
    AwaitingApproval,
    /// Executing.
    Running,
    /// Ended with this status.
    Ended(SubCallStatus),
}

/// One call as recorded, without its data; a passive record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CallRow {
    /// The call.
    pub call_id: ToolCallId,
    /// The script that made it; `None` for a script.
    pub script: Option<ToolCallId>,
    /// The tool.
    pub tool: String,
    /// What it acts on: paths, a command, or a script's first line. May be empty.
    pub subject: String,
    /// How far it got.
    pub state: CallState,
    /// Whether it started; a call that never did had no effect.
    pub started: bool,
    /// The exit code of a command.
    pub exit_code: Option<i32>,
    /// Whether it ended early after it may have changed something.
    pub partial_effects: bool,
    /// Bytes kept of its result.
    pub kept_bytes: u64,
    /// How long ago it ended.
    pub age: Option<Duration>,
    /// Calls of the session that may change files and had not finished when it ended.
    pub changes_since: u64,
    /// Whether the running turn made it.
    pub this_turn: bool,
}

/// What is kept of an ended call, apart from its text; a passive record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeptResult {
    /// What the tool returned, without its body; `None` when it returned nothing.
    pub result: Option<ScriptResult>,
    /// Its text, read with [`crate::BranchReads::read_range`]; `None` when it has none.
    pub capture: Option<OutputCapture>,
    /// Its result in short, or its error. May be empty.
    pub summary: String,
}

/// Begins each line of a script's summary that names a kept result.
pub const KEPT_PREFIX: &str = "[kept: ";
/// Begins the line above the form of a kept result.
pub const FORM_HEAD: &str = "[form of ";
/// Begins each line of such a form, which is made from data.
pub const FORM_LINE: &str = "  | ";

/// A call whose result can be recalled, displayed for the model with the way to do it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeptCall {
    /// The call.
    pub call_id: ToolCallId,
    /// The tool.
    pub tool: String,
    /// What it acted on; the display cuts a long one.
    pub subject: String,
    /// Bytes kept of its result.
    pub size: u64,
    /// The exit code of a command.
    pub exit_code: Option<i32>,
}

impl fmt::Display for KeptCall {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let subject = self
            .subject
            .replace(char::is_control, " ")
            .replace('"', "'");
        let subject = subject.trim();
        formatter.write_str(&self.tool)?;
        if !subject.is_empty() {
            let end = subject.floor_char_boundary(MAX_SUBJECT_BYTES);
            let dots = if end < subject.len() { "..." } else { "" };
            write!(
                formatter,
                " \"{}{dots}\"",
                subject.get(..end).unwrap_or_default()
            )?;
        }
        match self.size {
            bytes @ 0..1024 => write!(formatter, ", {bytes} B"),
            bytes @ 1024..1_048_576 => write!(formatter, ", {} KB", bytes / 1024),
            bytes => write!(formatter, ", {} MB", bytes / 1_048_576),
        }?;
        if let Some(code) = self.exit_code {
            write!(formatter, ", exit {code}")?;
        }
        write!(
            formatter,
            ": recall(\"{}\")",
            CallIdPrefix::short(self.call_id)
        )
    }
}

#[cfg(test)]
mod tests;
