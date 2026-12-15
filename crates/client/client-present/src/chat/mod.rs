//! Chat wording: tool rows, approval questions, the working line and the composer.
use crate::prelude::*;

use client_state::view::{ToolStatus, TurnPhase};

/// What a tool call does, as far as the row's wording is concerned.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolKind {
    /// Reads a file.
    Read,
    /// Searches the project.
    Search,
    /// Changes part of a file.
    Edit,
    /// Writes a whole file.
    Write,
    /// Runs a command.
    Run,
    /// Anything else.
    Other,
}

/// The kind of the built-in tool called `name`.
pub fn tool_kind(name: &str) -> ToolKind {
    match name {
        "read_file" => ToolKind::Read,
        "search" => ToolKind::Search,
        "edit" => ToolKind::Edit,
        "write" => ToolKind::Write,
        "run_command" => ToolKind::Run,
        _ => ToolKind::Other,
    }
}

/// The verb that opens a tool row, for a call that is `done` or still going.
pub const fn tool_verb(kind: ToolKind, done: bool) -> &'static str {
    match (kind, done) {
        (ToolKind::Read, true) => "Read",
        (ToolKind::Read, false) => "Reading",
        (ToolKind::Search, true) => "Searched",
        (ToolKind::Search, false) => "Searching",
        (ToolKind::Edit, true) => "Edited",
        (ToolKind::Edit, false) => "Editing",
        (ToolKind::Write, true) => "Wrote",
        (ToolKind::Write, false) => "Writing",
        (ToolKind::Run, true) => "Ran",
        (ToolKind::Run, false) => "Running",
        (ToolKind::Other, true) => "Used",
        (ToolKind::Other, false) => "Using",
    }
}

/// The fact at the end of a finished row; `None` when success needs no words.
pub fn tool_result(kind: ToolKind, status: ToolStatus, exit_code: Option<i32>) -> Option<Wording> {
    match (status, kind, exit_code) {
        (ToolStatus::Ok, ToolKind::Run, _) => Some(Wording::label("Done")),
        (ToolStatus::Ok, ..) => None,
        (ToolStatus::Error, ToolKind::Run, Some(_)) => Some(Wording::label("Failed")),
        (other, ..) => Some(crate::tool_status(other)),
    }
}

/// The question on an approval card.
pub const fn approval_question(kind: ToolKind) -> &'static str {
    match kind {
        ToolKind::Read => "Let hn-code read this file?",
        ToolKind::Search => "Let hn-code search the project?",
        ToolKind::Edit => "Let hn-code edit this file?",
        ToolKind::Write => "Let hn-code write this file?",
        ToolKind::Run => "Let hn-code run this command?",
        ToolKind::Other => "Let hn-code use this tool?",
    }
}

/// Answers on an approval card.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApprovalAnswer {
    /// Allow this call only.
    Once,
    /// Allow matching calls for the rest of the session.
    ThisSession,
    /// Refuse.
    Deny,
}

/// The label of an approval answer.
pub const fn approval_answer(answer: ApprovalAnswer) -> &'static str {
    match answer {
        ApprovalAnswer::Once => "Allow once",
        ApprovalAnswer::ThisSession => "Allow for this session",
        ApprovalAnswer::Deny => "Don't allow",
    }
}

/// The line under the transcript while the agent is busy.
pub fn working(phase: Option<TurnPhase>, waiting_on_you: bool) -> Wording {
    if waiting_on_you || phase == Some(TurnPhase::AwaitingApproval) {
        return Wording::label("Waiting for you");
    }
    Wording::label(match phase {
        Some(TurnPhase::Stopping) => "Stopping…",
        Some(TurnPhase::WaitingForWorkspace | TurnPhase::WaitingForResource) => "Waiting…",
        _ => "Working…",
    })
}

/// The composer's placeholder; messages sent while working are queued.
pub const fn composer_hint(started: bool, working: bool) -> &'static str {
    match (started, working) {
        (_, true) => "Type a follow-up; it is sent when this finishes",
        (true, false) => "Type a follow-up",
        (false, false) => "Ask anything, or describe a change…",
    }
}

/// The model chip when the session's own model is in use.
pub const fn session_model() -> &'static str {
    "Session model"
}

/// The label of the model picker.
pub const fn model_picker() -> &'static str {
    "Model"
}

/// The label of the mode picker.
pub const fn mode_picker() -> &'static str {
    "How hn-code works"
}

/// A thought that is still being written.
pub const fn thinking() -> &'static str {
    "Thinking…"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_read_in_both_tenses() {
        assert_eq!(tool_verb(tool_kind("run_command"), false), "Running");
        assert_eq!(tool_verb(tool_kind("edit"), true), "Edited");
        assert_eq!(tool_verb(tool_kind("mystery"), true), "Used");
    }

    #[test]
    fn success_is_quiet_except_for_commands() {
        let said = |kind, status, code| tool_result(kind, status, code).map(|w| w.headline);
        assert_eq!(said(ToolKind::Read, ToolStatus::Ok, None), None);
        assert_eq!(
            said(ToolKind::Run, ToolStatus::Ok, Some(0)).as_deref(),
            Some("Done")
        );
        assert_eq!(
            said(ToolKind::Run, ToolStatus::Error, Some(2)).as_deref(),
            Some("Failed")
        );
        assert_eq!(
            said(ToolKind::Read, ToolStatus::Denied, None).as_deref(),
            Some("Denied")
        );
    }

    #[test]
    fn waiting_on_the_user_is_named() {
        assert_eq!(working(None, true).headline, "Waiting for you");
        assert_eq!(
            working(Some(TurnPhase::Stopping), false).headline,
            "Stopping…"
        );
        assert_eq!(
            working(Some(TurnPhase::Streaming), false).headline,
            "Working…"
        );
    }
}
