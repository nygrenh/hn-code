//! Script wording: the card's counts, its children, and the approvals under it.
use crate::prelude::*;

use client_state::view::{
    AheadView, ChildSummaryView, ContentView, SessionView, ToolCallState, ToolCallView, ToolStatus,
    TranscriptEntry, TurnState, json_str_field, json_str_start,
};

pub use files::file_counts;
pub use pages::ScriptPages;

mod files;
mod pages;

/// The source in a script call's complete arguments.
pub fn source_in(args: &str) -> Option<String> {
    json_str_field(args, "code")
}

/// The source of a script call; `None` when its arguments are not at hand.
pub fn script_source(call: &ToolCallView) -> Option<String> {
    call.arg_str("code")
}

/// The start of a script's source; all of it when `args` are complete.
pub fn source_start(args: &str) -> Option<String> {
    json_str_start(args, "code")
}

/// The [`script_title`] of the script in `args`, which may be cut; empty when unreadable.
pub fn title_in(args: &str) -> String {
    source_start(args).map_or_else(String::new, |source| script_title(&source))
}

/// The model's short description of a script call, when it gave one.
pub fn script_short_description(call: &ToolCallView) -> Option<&str> {
    let client_state::re_exports::ToolSubject::Delegated { short_description } = &call.subject
    else {
        return None;
    };
    let text = short_description.as_str();
    (!text.is_empty()).then_some(text)
}

/// The title of a script call, also when only the start of its arguments is at hand.
pub fn call_title(call: &ToolCallView) -> String {
    if let Some(description) = script_short_description(call) {
        return description.to_owned();
    }
    let (ContentView::Inline(args) | ContentView::Blob { preview: args, .. }) = &call.args;
    title_in(args)
}

/// The line of `call`'s source that `hint` names, and its text.
///
/// The text is empty when the line is past the part of a long script that is at hand.
pub fn call_line(call: &ToolCallView, hint: u32) -> Option<(u32, String)> {
    let ContentView::Blob { preview, .. } = &call.args else {
        let source = script_source(call)?;
        return script_line(&source, hint).map(|(line, text)| (line, text.to_owned()));
    };
    let start = source_start(preview).unwrap_or_default();
    // The last line may be cut.
    let known = start.rsplit_once('\n').map_or("", |(known, _)| known);
    let line = hint.max(1);
    let at = usize::try_from(line - 1).ok()?;
    let text = known.lines().nth(at).unwrap_or_default().trim();
    Some((line, text.to_owned()))
}

/// The line that says most about a script: its opening comment, else its first statement.
pub fn script_title(source: &str) -> String {
    source
        .lines()
        .map(str::trim)
        .find(|line| {
            let import = line.starts_with("import ") || line.starts_with("from ");
            !line.is_empty() && !line.starts_with("# options:") && !import
        })
        .map(|line| line.trim_start_matches('#').trim().to_owned())
        .unwrap_or_default()
}

/// The 1-based line a hint names and its text, clamped to the source.
pub fn script_line(source: &str, hint: u32) -> Option<(u32, &str)> {
    let last = u32::try_from(source.lines().count()).unwrap_or(u32::MAX);
    if last == 0 {
        return None;
    }
    let line = hint.clamp(1, last);
    let at = usize::try_from(line - 1).ok()?;
    source.lines().nth(at).map(|text| (line, text.trim()))
}

/// How many approvals wait.
pub fn waiting_for_approval(count: u32) -> String {
    format!("{count} waiting for approval")
}

/// How many calls a script made.
pub fn call_count(count: u32) -> String {
    crate::plural(u64::from(count), "call", "calls")
}

/// How far a running script is.
pub fn children_finished(summary: &ChildSummaryView) -> String {
    format!(
        "{} of {} finished",
        summary.completed,
        call_count(summary.admitted)
    )
}

/// The calls that wait or run now.
pub fn in_flight(count: u32) -> String {
    format!("{count} running")
}

/// The parts of a script's summary line; empty before its first call.
pub fn script_counts(summary: &ChildSummaryView, done: bool) -> Vec<String> {
    if summary.admitted == 0 {
        return if done {
            vec!["No calls".into()]
        } else {
            Vec::new()
        };
    }
    let mut parts = vec![if done || summary.completed == 0 {
        call_count(summary.admitted)
    } else {
        children_finished(summary)
    }];
    for (code, count) in (1..).zip(summary.statuses) {
        let status = ToolStatus::from_code(code);
        if count > 0 && status != ToolStatus::Ok {
            let word = crate::tool_status(status).headline(Case::Lower);
            parts.push(format!("{count} {word}"));
        }
    }
    parts
}

/// The newest call of a script, such as `Latest: Read src/lib.rs`.
pub fn latest_child(summary: &ChildSummaryView) -> Option<String> {
    let tool = summary.latest_tool.as_deref()?;
    let kind = crate::tool_kind(tool);
    let verb = crate::tool_verb(kind, summary.latest_status.is_some());
    // An unnamed subject falls back to the tool where the verb does not say it.
    let subject = match (&summary.latest_subject, kind) {
        (Some(subject), _) => subject.as_str(),
        (None, crate::ToolKind::Other) => tool,
        (None, _) => "",
    };
    let first = subject.lines().next().unwrap_or_default();
    Some(format!("Latest: {verb} {first}").trim_end().to_owned())
}

/// The action that refuses every waiting call of a script.
pub const fn deny_all() -> &'static str {
    "Deny all from this script"
}

/// The action that shows the next waiting approval.
pub const fn next_approval() -> &'static str {
    "Next approval"
}

/// Whether the session's latest turn runs a script now.
pub fn runs_script(view: &SessionView) -> bool {
    let turn = view.turns.last();
    turn.is_some_and(|turn| {
        matches!(turn.state, TurnState::Running { .. })
            && turn.entries.iter().rev().any(|entry| {
                matches!(entry, TranscriptEntry::Tool(call)
                    if matches!(call.state, ToolCallState::Running { .. })
                        && crate::tool_kind(&call.tool) == crate::ToolKind::Script)
            })
    })
}

/// A message the script will stop for at its next call.
pub const fn steer_pending() -> &'static str {
    "Your message is waiting; the script ends at its next call"
}

/// Above a script whose complete source is not held.
pub const fn incomplete_source() -> &'static str {
    "Showing a preview of the script"
}

/// While a script's complete source is read.
pub const fn fetching_source() -> &'static str {
    "Showing a preview; reading the complete script…"
}

/// A script whose complete source could not be read.
pub const fn source_unavailable() -> &'static str {
    "Showing a preview; the complete script could not be read"
}

/// Approvals that replay has not reached yet.
pub fn waiting_ahead(view: &AheadView) -> String {
    let more = if view.more { "+" } else { "" };
    format!("{}{more} waiting for approval", view.approvals.len())
}

/// The open calls of a script that replay has not reached; `None` without any.
pub fn running_ahead(view: &AheadView) -> Option<String> {
    match view.running_total() {
        0 => None,
        1 => Some("1 open call".to_owned()),
        many => Some(format!("{many} open calls")),
    }
}

/// Why an approval ahead of replay can only be refused.
pub const fn ahead_limits() -> &'static str {
    "Still catching up. You can refuse now and allow once the conversation is complete."
}

/// Above an approval whose complete arguments are not shown.
pub const fn incomplete_args() -> &'static str {
    "Incomplete preview of the arguments"
}

/// While an approval's complete arguments are read.
pub const fn fetching_args() -> &'static str {
    "Reading the complete arguments…"
}

/// An approval whose complete arguments could not be read.
pub const fn args_unavailable() -> &'static str {
    "The complete arguments could not be read. You can still refuse."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_skip_options_and_imports() {
        let source = "# options: {\"timeout_ms\": 5}\nimport json\n\n# Rename the helper\nx = 1";
        assert_eq!(script_title(source), "Rename the helper");
        assert_eq!(script_title("import re\nprint(1)"), "print(1)");
        assert_eq!(script_title("\n"), "");
    }

    #[test]
    fn a_line_hint_outside_the_source_is_clamped() {
        let source = "a = 1\n  await b()\n";
        assert_eq!(script_line(source, 2), Some((2, "await b()")));
        assert_eq!(script_line(source, 0), Some((1, "a = 1")));
        assert_eq!(script_line(source, 900), Some((2, "await b()")));
        assert_eq!(script_line("", 1), None);
    }

    #[test]
    fn a_cut_script_keeps_its_title_and_the_lines_at_hand() {
        let mut call = crate::chat::tests::call("run_script", "");
        call.args = ContentView::Blob {
            blob: client_state::view::BlobRefView {
                digest: client_state::re_exports::BlobDigest::of(b""),
                size: 90_000,
                media_type: "application/json".into(),
            },
            preview: r##"{"code":"# Write the guide\nawait tools.write(\ntext='cut \u00"##.into(),
        };
        assert_eq!(call_title(&call), "Write the guide");
        assert_eq!(crate::tool_subject(&call), "Write the guide");
        let line = |hint| call_line(&call, hint);
        assert_eq!(line(2), Some((2, "await tools.write(".to_owned())));
        // The cut line and the ones after it have no text.
        assert_eq!(line(3), Some((3, String::new())));
        assert_eq!(line(4000), Some((4000, String::new())));
        call.args = ContentView::Inline(r#"{"code":"a = 1\nb = 2"}"#.into());
        assert_eq!(call_line(&call, 9), Some((2, "b = 2".to_owned())));
        assert_eq!(title_in("{"), "");
    }

    #[test]
    fn a_short_description_titles_the_script_in_place_of_its_first_line() {
        let mut call = crate::chat::tests::call(
            "run_script",
            r##"{"code":"# Write the guide\nawait tools.write()"}"##,
        );
        // Without a description the first line still names it.
        assert_eq!(call_title(&call), "Write the guide");
        assert_eq!(script_short_description(&call), None);
        call.subject = client_state::re_exports::ToolSubject::Delegated {
            short_description: client_state::re_exports::BoundedText::new("write the guide")
                .unwrap(),
        };
        assert_eq!(call_title(&call), "write the guide");
        assert_eq!(crate::tool_subject(&call), "write the guide");
        // An empty description falls back to the source.
        call.subject = client_state::re_exports::ToolSubject::Delegated {
            short_description: client_state::re_exports::BoundedText::default(),
        };
        assert_eq!(call_title(&call), "Write the guide");
    }

    #[test]
    fn counts_name_every_unsuccessful_status() {
        let mut summary = ChildSummaryView {
            admitted: 9,
            completed: 6,
            ..ChildSummaryView::default()
        };
        summary.statuses[0] = 3;
        summary.statuses[1] = 2;
        summary.statuses[6] = 1;
        assert_eq!(
            script_counts(&summary, false),
            ["6 of 9 calls finished", "2 failed", "1 denied"]
        );
        assert_eq!(
            script_counts(&summary, true).first().map(String::as_str),
            Some("9 calls")
        );
        assert_eq!(
            script_counts(&ChildSummaryView::default(), true),
            ["No calls"]
        );
        assert!(script_counts(&ChildSummaryView::default(), false).is_empty());
    }

    #[test]
    fn the_latest_call_reads_in_its_tense() {
        let mut summary = ChildSummaryView {
            latest_tool: Some("read_file".into()),
            latest_subject: Some("src/lib.rs".into()),
            ..ChildSummaryView::default()
        };
        assert_eq!(
            latest_child(&summary).as_deref(),
            Some("Latest: Reading src/lib.rs")
        );
        summary.latest_status = Some(ToolStatus::Ok);
        summary.latest_subject = None;
        assert_eq!(latest_child(&summary).as_deref(), Some("Latest: Read"));
        assert_eq!(latest_child(&ChildSummaryView::default()), None);
    }
}
