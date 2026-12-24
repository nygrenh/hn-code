//! The notes a turn opens with: its mode, how the turn before it ended, and its plan.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::ChatMessage;
use session::{PlanText, re_exports::Mode};

use super::root::plan_text;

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
             tools. Commands and changes to project files are refused; you may write in SCRATCH. \
             When you know enough, call propose_plan(title, plan) once, alone in its script, then \
             end your answer with one or two sentences. The plan is the text or the Path of a file \
             in SCRATCH, at most 24576 bytes. You can draft it there and edit it; what you propose \
             is a copy, so propose again after later edits. A plan can refer to other files in \
             SCRATCH by path. Do not repeat the plan in the answer, and do not ask for permission \
             to start; the user decides in the app.\n\
             A good plan lets someone else do the work without asking you: the goal, the changes \
             and where they go, the order, how to check the result, and what you assumed. Facts \
             you can look up are not questions. If a choice is really the user's, ask it instead \
             of proposing a plan.\n\
             If the user wants changes, propose a complete new plan.]"
        }
        Mode::Ask => {
            "[Note from the system: the mode is now \"Answer questions\". Read and answer. \
             Changes to files and commands are refused.]"
        }
    }
}

/// What a turn that carries out a plan is told. The plan is left out when it is in the root.
pub(super) fn plan_note(plan: Option<&PlanText>) -> String {
    let place = if plan.is_some() { "below" } else { "above" };
    let note = format!(
        "[Note from the system: the user accepted the plan {place}. Carry it out. The project may \
         have changed since the plan was made, so check before you edit. If the plan turns out to \
         be wrong, say so and stop before doing something different.]"
    );
    match plan {
        Some(plan) => format!("{note}{SEPARATOR}{}", plan_text(plan)),
        None => note,
    }
}

/// Tells the model that it does not see the whole conversation.
pub(super) const LEFT_OUT_NOTE: &str = "[Note from the system: older turns of this conversation no \
     longer fit and are left out here. Results of their scripts are kept: recent_calls() lists \
     them, recall(id) returns one. If you need something else from them, say that you cannot see \
     it and ask the user.]";

/// Bytes [`open_with`] adds for `note` at most.
pub(super) const fn note_bytes(note: &str) -> usize {
    note.len() + SEPARATOR.len()
}

/// Puts `notes` before a turn's messages. They join the first one only when the user wrote it,
/// `opens`: anything else was sent before and must not change.
pub(super) fn open_with(notes: &[&str], opens: bool, messages: &mut Vec<ChatMessage>) {
    if notes.is_empty() {
        return;
    }
    let head = notes.join(SEPARATOR);
    match messages.first_mut() {
        Some(ChatMessage::User { text }) if opens => {
            *text = format!("{head}{SEPARATOR}{text}");
        }
        _ => messages.insert(0, ChatMessage::User { text: head }),
    }
}
