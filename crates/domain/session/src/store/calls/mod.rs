//! The calls of a branch, as a later script of it finds them.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use event_records::{BoundedText, ToolStatus, ToolSubject};
use id_base::{ToolCallId, TurnId};
use time_base::Timestamp;
use work_queue::Effects;

use crate::ToolCallState;

/// Which calls of a branch to read; an empty filter selects every call but scripts.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CallFilter {
    /// Only ids from the first to the second, both included, scripts among them.
    pub ids: Option<(ToolCallId, ToolCallId)>,
    /// Only calls of this turn.
    pub turn: Option<TurnId>,
    /// Only calls this script made.
    pub parent: Option<ToolCallId>,
    /// Only calls of this tool; the way to list scripts.
    pub tool: Option<String>,
    /// Only calls whose [`subject_text`] has this text.
    pub contains: Option<String>,
    /// Leaves out this script and the calls it made.
    pub except: Option<ToolCallId>,
}

/// What a call was and how it ended, without its data.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CallHead {
    pub tool_call_id: ToolCallId,
    pub turn_id: TurnId,
    /// The script that made it; `None` for a script.
    pub parent: Option<ToolCallId>,
    pub tool_name: BoundedText<64>,
    pub subject: ToolSubject,
    pub state: ToolCallState,
    pub status: Option<ToolStatus>,
    /// Whether it started; a call that never did had no effect.
    pub started: bool,
    pub exit_code: Option<i32>,
    pub partial_effects: Effects,
    /// Bytes of text kept of it.
    pub kept_bytes: u64,
    /// When it ended.
    pub ended_at: Option<Timestamp>,
    /// Calls and `!` commands of the session that may change files and had not finished when
    /// it ended.
    pub changes_since: u64,
}

/// What a call acts on, as one display text; a script shows its short description.
pub fn subject_text(subject: &ToolSubject) -> String {
    match subject {
        ToolSubject::Refusal => String::new(),
        ToolSubject::Delegated { short_description } => short_description.as_str().to_owned(),
        ToolSubject::Paths { paths, omitted } => {
            let shown = join(paths.iter().map(|path| path.as_str()), ", ");
            with_omitted(shown, u64::from(*omitted), "paths")
        }
        ToolSubject::Argv { words, omitted } => {
            let shown = join(words.iter().map(|word| word.as_str()), " ");
            with_omitted(shown, u64::from(*omitted), "words")
        }
        ToolSubject::OpaqueCommand {
            text,
            omitted_bytes,
        } => with_omitted(text.as_str().to_owned(), *omitted_bytes, "bytes"),
        ToolSubject::Other(text) => text.as_str().to_owned(),
    }
}

fn with_omitted(shown: String, omitted: u64, unit: &str) -> String {
    if omitted == 0 {
        shown
    } else {
        format!("{shown} … (+{omitted} more {unit})")
    }
}

fn join<'a>(parts: impl Iterator<Item = &'a str>, separator: &str) -> String {
    parts.collect::<Vec<_>>().join(separator)
}
