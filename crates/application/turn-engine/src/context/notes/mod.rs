//! The notes a turn opens with: its mode, and how the turn before it ended.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::ChatMessage;
use session::re_exports::Mode;

/// Between a note and the text after it.
const SEPARATOR: &str = "\n\n";

/// What the model is told about `mode`.
pub(super) const fn mode_note(mode: Mode) -> &'static str {
    match mode {
        Mode::Agent => {
            "[Note from the system: the mode is now \"Do the work\". You may change files and run \
             commands. The user may be asked first.]"
        }
        Mode::Plan => {
            "[Note from the system: the mode is now \"Plan first\". Investigate with read-only \
             tools. Changes to files and commands are refused. When you know enough, answer with \
             one concrete plan, then stop and wait for the user. Do not start the work, and do \
             not ask for permission to start.\n\
             A good plan lets someone else do the work without asking you: the goal, the changes \
             and where they go, the order, how to check the result, and what you assumed. Facts \
             you can look up are not questions. If a choice is really the user's, ask it instead \
             of proposing a plan.\n\
             If the user wants changes, answer with a complete new plan.]"
        }
        Mode::Ask => {
            "[Note from the system: the mode is now \"Answer questions\". Read and answer. \
             Changes to files and commands are refused.]"
        }
    }
}

/// Bytes [`open_with`] adds for `note` at most.
pub(super) const fn note_bytes(note: &str) -> usize {
    note.len() + SEPARATOR.len()
}

/// Puts `note` before the turn's first message. It joins a user message, because some
/// chat templates refuse two user messages in a row.
pub(super) fn open_with(note: &str, messages: &mut Vec<ChatMessage>) {
    if let Some(ChatMessage::User { text }) = messages.first_mut() {
        *text = format!("{note}{SEPARATOR}{text}");
    } else {
        let text = note.to_owned();
        messages.insert(0, ChatMessage::User { text });
    }
}
