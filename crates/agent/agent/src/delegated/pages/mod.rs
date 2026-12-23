//! What a script reads about earlier calls: capture facts and pages of call rows.
use crate::prelude::*;

use id_base::{ToolCallId, TurnId};

/// Largest page cursor, in bytes.
pub const MAX_PAGE_CURSOR_BYTES: usize = 256;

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

/// One script or child call as recorded; a passive record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CallRow {
    /// The call; pass it to [`crate::BranchReads::read_range`] once it ended.
    pub call_id: ToolCallId,
    /// Its turn.
    pub turn_id: TurnId,
    /// Its position among its parent's calls, or in its model round.
    pub ordinal: u32,
    /// The tool.
    pub tool: String,
    /// What it acts on: paths, a command or a short description. May be empty.
    pub subject: String,
    /// How far it got.
    pub state: CallState,
    /// Whether it started; a call that never did had no effect.
    pub started: bool,
    /// The exit code of a command.
    pub exit_code: Option<i32>,
    /// Its result in short, or its error. May be empty.
    pub summary: String,
    /// How long it ran.
    pub duration_ms: Option<u64>,
    /// Whether it ended early after it may have changed something.
    pub partial_effects: bool,
    /// Its output; `None` when it recorded none.
    pub capture: Option<OutputCapture>,
    /// The calls a script made; `None` for any other tool and a running script.
    pub children: Option<u32>,
}

/// Where the next page continues. The text is opaque to its holder.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct PageCursor(String);

impl PageCursor {
    /// Validates a cursor handed back by a script.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] for an empty cursor, one over
    /// [`MAX_PAGE_CURSOR_BYTES`] or one with a control character. No side effects.
    pub fn try_new(cursor: impl Into<String>) -> Result<Self, Error> {
        let cursor = cursor.into();
        if !crate::text::is_label(&cursor, MAX_PAGE_CURSOR_BYTES) {
            return Err(agent_err!(InvalidRequest, "page cursor is invalid"));
        }
        Ok(Self(cursor))
    }

    /// Borrows the cursor's text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A page of whole rows; a passive record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CallPage {
    /// The rows, oldest first.
    pub rows: Vec<CallRow>,
    /// Every row up to `high_water`, on this page or not.
    pub total: u32,
    /// The bound the first page fixed: a child count, or an event sequence for scripts.
    pub high_water: u64,
    /// The next page; `None` on the last.
    pub next: Option<PageCursor>,
}
