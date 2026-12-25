//! Chat wording: tool rows, approval questions, the working line and the composer.
use crate::prelude::*;

use client_state::re_exports::ToolSubject;
use client_state::view::{
    AllowRule, ContentView, FileChange, RuleMatcher, ScriptRowView, ToolCallView, ToolStatus,
    TurnPhase, WorkStatus, json_str_field, subject_text,
};

/// What a tool call does, as far as the row's wording is concerned.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolKind {
    /// Reads a file.
    Read,
    /// Searches the project.
    Search,
    /// Lists files of the project.
    Find,
    /// Changes part of a file.
    Edit,
    /// Writes a whole file.
    Write,
    /// Runs a command.
    Run,
    /// Runs a script that makes the other calls.
    Script,
    /// Anything else.
    Other,
}

/// The kind of the built-in tool called `name`.
pub fn tool_kind(name: &str) -> ToolKind {
    match name {
        "read_file" => ToolKind::Read,
        "search" => ToolKind::Search,
        "find_files" => ToolKind::Find,
        "edit" => ToolKind::Edit,
        "write" => ToolKind::Write,
        "run_command" => ToolKind::Run,
        "run_script" => ToolKind::Script,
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
        (ToolKind::Find, true) => "Listed files",
        (ToolKind::Find, false) => "Listing files",
        (ToolKind::Edit, true) => "Edited",
        (ToolKind::Edit, false) => "Editing",
        (ToolKind::Write, true) => "Wrote",
        (ToolKind::Write, false) => "Writing",
        (ToolKind::Run, true) => "Ran",
        (ToolKind::Run, false) => "Running",
        (ToolKind::Script, true) => "Ran script",
        (ToolKind::Script, false) => "Running script",
        (ToolKind::Other, true) => "Used",
        (ToolKind::Other, false) => "Using",
    }
}

/// The verb for a call that has not started.
pub const fn tool_request(kind: ToolKind) -> &'static str {
    match kind {
        ToolKind::Read => "Read",
        ToolKind::Search => "Search",
        ToolKind::Find => "List files",
        ToolKind::Edit => "Edit",
        ToolKind::Write => "Write",
        ToolKind::Run => "Run",
        ToolKind::Script => "Run script",
        ToolKind::Other => "Use",
    }
}

/// The arguments that name what a `kind` of call acts on; the first one given counts.
const fn subject_fields(kind: ToolKind) -> &'static [&'static str] {
    match kind {
        ToolKind::Run => &["command"],
        ToolKind::Search => &["pattern"],
        ToolKind::Find => &["pattern", "path"],
        ToolKind::Read | ToolKind::Edit | ToolKind::Write => &["path"],
        ToolKind::Script | ToolKind::Other => &[],
    }
}

/// What a call acts on: the command, the path, the search text, the glob or a script's first line.
pub fn tool_subject(call: &ToolCallView) -> String {
    let args = match &call.args {
        ContentView::Inline(text) => Some(text.as_str()),
        // The start of a script names it; other arguments are read whole or not at all.
        ContentView::Blob { preview, .. } if tool_kind(&call.tool) == ToolKind::Script => {
            Some(preview.as_str())
        }
        ContentView::Blob { .. } => None,
    };
    subject(&call.tool, &call.subject, args).unwrap_or_default()
}

/// [`tool_subject`] for a row; a command outside the project's top folder also names its folder.
pub fn tool_line(call: &ToolCallView) -> String {
    let folder = match &call.args {
        ContentView::Inline(args) => args_folder(&call.tool, args),
        ContentView::Blob { .. } => None,
    };
    line(tool_subject(call), folder)
}

/// What a listed child acts on, as [`tool_line`] says it.
pub fn row_line(row: &ScriptRowView) -> String {
    let subject = subject(&row.tool, &row.subject, Some(&row.args_preview)).unwrap_or_default();
    line(subject, args_folder(&row.tool, &row.args_preview))
}

/// [`args_subject`] as [`tool_line`] says it.
pub fn args_line(tool: &str, args: &str) -> String {
    line(args_subject(tool, args), args_folder(tool, args))
}

fn line(subject: String, folder: Option<String>) -> String {
    match folder {
        Some(folder) => {
            let first = subject.lines().next().unwrap_or_default();
            format!("{first} ({folder})")
        }
        None => subject,
    }
}

/// Where a command starts, such as `in crates/foo`; `None` for the project's top folder.
pub fn args_folder(tool: &str, args: &str) -> Option<String> {
    if tool_kind(tool) != ToolKind::Run {
        return None;
    }
    let cwd = json_str_field(args, "cwd")?;
    // A refused call keeps the spelling the model gave.
    let top = !cwd.starts_with('/') && cwd.split('/').all(|part| matches!(part, "" | "."));
    (!top).then(|| format!("in {}", cwd.replace(char::is_control, " ")))
}

/// Whole paths come from the master, normalized; other subjects read best from complete arguments.
fn subject(tool: &str, subject: &ToolSubject, args: Option<&str>) -> Option<String> {
    let derived = subject_text(subject);
    let kind = tool_kind(tool);
    if matches!(subject, ToolSubject::Paths { omitted: 0, .. })
        && kind != ToolKind::Search
        && derived.is_some()
    {
        return derived;
    }
    if kind == ToolKind::Script {
        // A script's short description names it; otherwise its first line does.
        return match derived {
            Some(summary) => Some(summary),
            None => args.map(crate::title_in),
        };
    }
    let fields = subject_fields(kind);
    if fields.is_empty() {
        return Some(tool.to_owned());
    }
    let named = args.and_then(|args| fields.iter().find_map(|field| json_str_field(args, field)));
    // The generic text of an unnamed subject says nothing.
    named.or(derived.filter(|_| !matches!(subject, ToolSubject::Other(_))))
}

/// What a call acts on, read from its JSON argument text; empty when unreadable.
pub fn args_subject(tool: &str, args: &str) -> String {
    subject(tool, &ToolSubject::Refusal, Some(args)).unwrap_or_default()
}

/// The text an edit or a write replaces and the text it leaves.
pub fn tool_change(call: &ToolCallView) -> Option<(String, String)> {
    match tool_kind(&call.tool) {
        ToolKind::Edit => Some((call.arg_str("old")?, call.arg_str("new")?)),
        ToolKind::Write => Some((String::new(), call.arg_str("content")?)),
        ToolKind::Read
        | ToolKind::Search
        | ToolKind::Find
        | ToolKind::Run
        | ToolKind::Script
        | ToolKind::Other => None,
    }
}

/// The fact at the end of a finished row; `None` when success needs no words.
pub fn tool_result(kind: ToolKind, status: ToolStatus, exit_code: Option<i32>) -> Option<Wording> {
    match (status, kind, exit_code) {
        (ToolStatus::Ok, ToolKind::Run | ToolKind::Script, _) => Some(Wording::label("Done")),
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
        ToolKind::Find => "Let hn-code list the project's files?",
        ToolKind::Edit => "Let hn-code edit this file?",
        ToolKind::Write => "Let hn-code write this file?",
        ToolKind::Run => "Let hn-code run this command?",
        ToolKind::Script => "Let hn-code run this script?",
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

/// What an offered rule allows, naming its command words or path and its environment.
pub fn remember_label(rule: &AllowRule) -> String {
    let what = match (&rule.matcher, tool_kind(&rule.tool)) {
        (RuleMatcher::ArgvPrefix(argv), _) => {
            format!("Commands starting with \u{201c}{}\u{201d}", argv.join(" "))
        }
        (RuleMatcher::PathGlob(path), _) => format!("Changes to {path}"),
        (RuleMatcher::Any, ToolKind::Run) => "Every command".into(),
        (RuleMatcher::Any, ToolKind::Edit) => "Every edit".into(),
        (RuleMatcher::Any, ToolKind::Write) => "Every file write".into(),
        (RuleMatcher::Any, _) => "Everything this tool does".into(),
    };
    match crate::rule_scope(rule.effect, rule.environment) {
        Some(scope) => format!("{what} {scope}"),
        None => what,
    }
}

/// The line above the scope choice of "Allow for this session".
pub const fn remember_heading() -> &'static str {
    "Don't ask again this session for:"
}

/// The line under the transcript while the agent is busy.
///
/// `ahead` requests go to the model before this one.
pub fn working(phase: Option<TurnPhase>, ahead: Option<u32>, waiting_on_you: bool) -> Wording {
    if waiting_on_you || phase == Some(TurnPhase::AwaitingApproval) {
        return Wording::label("Waiting for you");
    }
    Wording::label(match phase {
        Some(TurnPhase::Stopping) => "Stopping…",
        Some(phase @ (TurnPhase::QueuedForModel | TurnPhase::WaitingForResource)) => {
            return crate::turn_phase(phase, ahead);
        }
        Some(TurnPhase::WaitingForWorkspace) => "Waiting…",
        _ => "Working…",
    })
}

/// [`working`] for `work`, which may be a summary between two steps of the response.
pub fn working_now(work: WorkStatus) -> Wording {
    if work.summary.is_none() {
        return working(work.phase, work.ahead, work.waiting_on.is_some());
    }
    let waits = [TurnPhase::QueuedForModel, TurnPhase::WaitingForResource];
    let wait = work.phase.filter(|phase| waits.contains(phase));
    let Some(phase) = wait else {
        return Wording::label("Summarising earlier messages…");
    };
    let wait = crate::turn_phase(phase, work.ahead).headline(Case::Lower);
    Wording {
        headline: format!("Summarising earlier messages: {wait}").into(),
        detail: None,
        next: None,
    }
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
pub(crate) mod tests {
    use client_state::re_exports::{Timestamp, TurnId};
    use id_base::SummaryId;

    use super::*;

    pub(crate) fn call(tool: &str, args: &str) -> ToolCallView {
        use client_state::view::{ContentView, PolicyDecision, ToolCallState};
        ToolCallView {
            id: client_state::re_exports::ToolCallId::from_bytes([1; 16]),
            round: 1,
            ordinal: 0,
            origin: client_state::re_exports::ToolOrigin::Model {
                provider_call_id: "call".try_into().expect("short id"),
                ordinal: 0,
            },
            subject: ToolSubject::Refusal,
            args_digest: client_state::re_exports::BlobDigest::of(args.as_bytes()),
            args_size: args.len() as u64,
            environment: None,
            requested_seq: 1,
            child_summary: client_state::view::ChildSummaryView::default(),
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
        for (args, subject) in [
            (r#"{"pattern":"*.rs","path":"src"}"#, "*.rs"),
            (r#"{"path":"src"}"#, "src"),
            ("{}", ""),
        ] {
            assert_eq!(tool_subject(&call("find_files", args)), subject);
        }
        let script = call(
            "run_script",
            r##"{"code":"# Find users\nawait tools.search()"}"##,
        );
        assert_eq!(tool_subject(&script), "Find users");
    }

    #[test]
    fn a_commands_folder_is_named_unless_it_is_the_top_one() {
        let args = r#"{"cwd":"crates/foo","command":"cargo test"}"#;
        let run = call("run_command", args);
        assert_eq!(tool_line(&run), "cargo test (in crates/foo)");
        assert_eq!(tool_subject(&run), "cargo test");
        assert_eq!(
            args_folder("run_command", args).as_deref(),
            Some("in crates/foo")
        );
        let long = r#"{"cwd":"sub","command":"a\nb"}"#;
        assert_eq!(args_line("run_command", long), "a (in sub)");
        for args in [
            r#"{"command":"ls"}"#,
            r#"{"cwd":"","command":"ls"}"#,
            r#"{"cwd":".","command":"ls"}"#,
            r#"{"cwd":"./","command":"ls"}"#,
        ] {
            assert_eq!(args_line("run_command", args), "ls", "{args}");
            assert_eq!(args_folder("run_command", args), None, "{args}");
        }
        assert_eq!(args_folder("search", args), None);
    }

    #[test]
    fn the_masters_path_wins_over_the_argument() {
        let mut edit = call("edit", r#"{"path":"./src/../a.rs","old":"x","new":"y"}"#);
        let path = "a.rs".try_into().expect("short path");
        edit.subject = ToolSubject::Paths {
            paths: client_state::re_exports::BoundedVec::new(vec![path]).expect("one path"),
            omitted: 0,
        };
        assert_eq!(tool_subject(&edit), "a.rs");
        edit.subject = ToolSubject::Paths {
            paths: client_state::re_exports::BoundedVec::new(Vec::new()).expect("no path"),
            omitted: 1,
        };
        assert_eq!(tool_subject(&edit), "./src/../a.rs");
        edit.tool = "run_command".into();
        edit.subject = ToolSubject::Other("opaque subject".try_into().expect("short text"));
        edit.args = ContentView::Inline(r#"{"command":"a | b"}"#.into());
        assert_eq!(tool_subject(&edit), "a | b");
        edit.args = ContentView::Inline("{".into());
        assert_eq!(tool_subject(&edit), "");
        edit.subject = ToolSubject::OpaqueCommand {
            text: "a | b".try_into().expect("short text"),
            omitted_bytes: 9,
        };
        assert_eq!(tool_subject(&edit), "a | b \u{2026} (+9 more bytes)");
    }

    #[test]
    fn offers_name_what_they_allow() {
        let rule = |tool: &str, matcher| AllowRule {
            tool: tool.into(),
            effect: client_state::view::ToolEffect::RunProcess,
            matcher,
            environment: None,
        };
        let prefix = rule("run_command", RuleMatcher::ArgvPrefix(vec!["git".into()]));
        assert_eq!(
            remember_label(&prefix),
            "Commands starting with \u{201c}git\u{201d}"
        );
        assert_eq!(
            remember_label(&AllowRule {
                environment: Some(client_state::re_exports::EnvironmentIdentity::from_bytes(
                    [1; 32]
                )),
                ..rule("run_command", RuleMatcher::Any)
            }),
            "Every command while the project uses this environment"
        );
        assert_eq!(
            remember_label(&rule("run_command", RuleMatcher::Any)),
            "Every command"
        );
        assert_eq!(
            remember_label(&rule("edit", RuleMatcher::PathGlob("a.rs".into()))),
            "Changes to a.rs"
        );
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
        assert_eq!(tool_verb(tool_kind("find_files"), true), "Listed files");
        assert_eq!(tool_verb(tool_kind("find_files"), false), "Listing files");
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
        assert_eq!(working(None, None, true).headline, "Waiting for you");
        assert_eq!(
            working(Some(TurnPhase::Stopping), None, false).headline,
            "Stopping…"
        );
        assert_eq!(
            working(Some(TurnPhase::Streaming), None, false).headline,
            "Working…"
        );
    }

    #[test]
    fn a_summary_between_two_steps_is_named_with_its_wait() {
        let mut work = WorkStatus {
            turn: TurnId::from_bytes([1; 16]),
            summary: Some(SummaryId::from_bytes([1; 16])),
            phase: Some(TurnPhase::WaitingForModel),
            ahead: None,
            round: 2,
            since: Timestamp::UNIX_EPOCH,
            waiting_on: None,
        };
        let said = |work| working_now(work).headline.into_owned();
        assert_eq!(said(work), "Summarising earlier messages…");
        work.phase = Some(TurnPhase::QueuedForModel);
        work.ahead = Some(2);
        let wait = "Summarising earlier messages: waiting for the model, 2 ahead";
        assert_eq!(said(work), wait);
        work.summary = None;
        assert_eq!(said(work), "Waiting for the model, 2 ahead");
    }
}
