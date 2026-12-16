//! Chat wording: tool rows, approval questions, the working line and the composer.
use crate::prelude::*;

use client_state::view::{FileChange, ToolCallView, ToolStatus, TurnPhase};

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

/// The argument that names what a `kind` of call acts on.
const fn subject_field(kind: ToolKind) -> Option<&'static str> {
    match kind {
        ToolKind::Run => Some("command"),
        ToolKind::Search => Some("pattern"),
        ToolKind::Read | ToolKind::Edit | ToolKind::Write => Some("path"),
        ToolKind::Other => None,
    }
}

/// What a call acts on: the command, the path or the search text.
pub fn tool_subject(call: &ToolCallView) -> String {
    match subject_field(tool_kind(&call.tool)) {
        Some(field) => call.arg_str(field).unwrap_or_default(),
        None => call.tool.clone(),
    }
}

/// What a call acts on, read from its JSON argument text; empty when unreadable.
pub fn args_subject(tool: &str, args: &str) -> String {
    match subject_field(tool_kind(tool)) {
        Some(field) => client_state::view::json_str_field(args, field).unwrap_or_default(),
        None => tool.to_owned(),
    }
}

/// The text an edit or a write replaces and the text it leaves.
pub fn tool_change(call: &ToolCallView) -> Option<(String, String)> {
    match tool_kind(&call.tool) {
        ToolKind::Edit => Some((call.arg_str("old")?, call.arg_str("new")?)),
        ToolKind::Write => Some((String::new(), call.arg_str("content")?)),
        ToolKind::Read | ToolKind::Search | ToolKind::Run | ToolKind::Other => None,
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

/// How far a remembered approval reaches, narrowest first.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RememberScope {
    /// Commands that start with the same words.
    CommandStart,
    /// Files matching a path pattern.
    FilePattern,
    /// Everything this tool does.
    Everything,
}

impl RememberScope {
    /// The scopes that make sense for `kind`, narrowest first.
    pub const fn offered(kind: ToolKind) -> &'static [Self] {
        match kind {
            ToolKind::Run => &[Self::CommandStart, Self::Everything],
            ToolKind::Edit | ToolKind::Write => &[Self::FilePattern, Self::Everything],
            _ => &[Self::Everything],
        }
    }

    /// The choice's label for a call of `kind`.
    pub const fn label(self, kind: ToolKind) -> &'static str {
        match (self, kind) {
            (Self::CommandStart, _) => "Commands starting with…",
            (Self::FilePattern, _) => "Files matching…",
            (Self::Everything, ToolKind::Run) => "Every command",
            (Self::Everything, ToolKind::Edit | ToolKind::Write) => "Every file change",
            (Self::Everything, _) => "Everything this tool does",
        }
    }

    /// The label above the text the scope needs; `None` when it needs none.
    pub const fn field(self) -> Option<&'static str> {
        match self {
            Self::CommandStart => Some("Command starts with"),
            Self::FilePattern => Some("File path (* matches any part)"),
            Self::Everything => None,
        }
    }
}

/// The line above the scope choice of "Allow for this session".
pub const fn remember_heading() -> &'static str {
    "Don't ask again this session for:"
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

/// The tip of the icon that copies a message; a stored blob offers its preview.
pub const fn copy_message(preview: bool) -> &'static str {
    if preview {
        "Copy preview"
    } else {
        "Copy message"
    }
}

/// The tip of the icon that copies a turn's reply.
pub const fn copy_reply(preview: bool) -> &'static str {
    if preview {
        "Copy preview"
    } else {
        "Copy response"
    }
}

/// The tip of the icon that edits a message and sends it again.
pub const fn edit_message() -> &'static str {
    "Edit and resend"
}

/// The tip of the icon that asks for another response.
pub const fn regenerate() -> &'static str {
    "Regenerate response"
}

/// The model chip when the session's own model is in use.
pub const fn session_model() -> &'static str {
    "Session model"
}

/// The label of the model picker.
pub const fn model_picker() -> &'static str {
    "Model"
}

/// The line that sums up what a turn changed, such as `Changed` and `3 files`.
pub fn turn_changes(files_total: u32) -> (&'static str, String) {
    (
        "Changed",
        crate::plural(u64::from(files_total), "file", "files"),
    )
}

/// The verb in front of one changed file.
pub const fn file_change_verb(change: FileChange) -> &'static str {
    match change {
        FileChange::Added => "Added",
        FileChange::Modified => "Edited",
        FileChange::Deleted => "Deleted",
        FileChange::Renamed => "Renamed",
        FileChange::Unknown(_) => "Changed",
    }
}

/// What follows a list of changed files that shows only the first `shown` of `total`.
pub fn more_changed_files(shown: usize, total: u32) -> Option<String> {
    let rest = u64::from(total)
        .checked_sub(shown as u64)
        .filter(|rest| *rest > 0)?;
    Some(format!("and {rest} more"))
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

    fn call(tool: &str, args: &str) -> ToolCallView {
        use client_state::view::{ContentView, PolicyDecision, ToolCallState};
        ToolCallView {
            id: client_state::re_exports::ToolCallId::from_bytes([1; 16]),
            round: 1,
            ordinal: 0,
            tool: tool.to_owned(),
            effects: Vec::new(),
            args: ContentView::Inline(args.to_owned()),
            decision: PolicyDecision::AutoAllowed,
            matched_rule: None,
            requested_at: time_base::Timestamp::from_unix_millis(0).expect("epoch"),
            approval: None,
            state: ToolCallState::Requested,
        }
    }

    #[test]
    fn subjects_and_changes_come_from_the_arguments() {
        let run = call("run_command", r#"{"command":"cargo test"}"#);
        assert_eq!(tool_subject(&run), "cargo test");
        assert_eq!(tool_change(&run), None);
        let edit = call("edit", r#"{"path":"a.rs","old":"x","new":"y"}"#);
        assert_eq!(tool_subject(&edit), "a.rs");
        assert_eq!(tool_change(&edit), Some(("x".into(), "y".into())));
        let write = call("write", r#"{"path":"b","content":"hi"}"#);
        assert_eq!(tool_change(&write), Some((String::new(), "hi".into())));
        assert_eq!(tool_subject(&call("read_file", "{")), "");
        assert_eq!(tool_subject(&call("mystery", "{}")), "mystery");
    }

    #[test]
    fn approval_subjects_hide_the_json() {
        let args = r#"{"path":"calc.py","old":"a","new":"b"}"#;
        assert_eq!(args_subject("edit", args), "calc.py");
        assert_eq!(args_subject("run_command", r#"{"command":"ls"}"#), "ls");
        assert_eq!(args_subject("edit", r#"{"path":"calc"#), "");
        assert_eq!(args_subject("mystery", "{}"), "mystery");
    }

    #[test]
    fn turn_changes_read_plainly() {
        assert_eq!(turn_changes(1), ("Changed", "1 file".to_owned()));
        assert_eq!(turn_changes(3).1, "3 files");
        assert_eq!(file_change_verb(FileChange::Modified), "Edited");
        assert_eq!(more_changed_files(2, 5).as_deref(), Some("and 3 more"));
        assert_eq!(more_changed_files(2, 2), None);
    }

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
    fn message_actions_say_what_they_copy() {
        assert_eq!(copy_message(false), "Copy message");
        assert_eq!(copy_reply(false), "Copy response");
        assert_eq!(copy_message(true), copy_reply(true));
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
