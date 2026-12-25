//! Sinks for non-terminal output: final transcript rows as text, or NDJSON.
//! Both print each transcript unit once, in active-branch order.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::HashSet;

use client_state::re_exports::{ApprovalId, ItemId, SummaryChoiceId, ToolOrigin, TurnId};
use client_state::view::{
    ApprovalView, ChoiceQuestion, ChoicesView, ContentView, DiffSummaryView, SessionView,
    ToolCallView, TurnState, TurnView,
};
use id_base::PlanId;
use tui_inline::{Committer, WrapWidth};

pub(crate) use json::JsonSink;
pub(crate) use live::LiveSink;

mod json;
mod live;

/// Marks a replay after a branch switch or projection reset in plain text.
const REPLAY_MARKER: &str = "── transcript replayed ──";

/// Final transcript rows as plain text lines, no terminal control sequences.
/// A pending approval prints once as a prompt naming the answering commands.
#[derive(Debug, Default)]
pub(crate) struct PlainSink {
    committer: Committer,
    prompted: HashSet<ApprovalId>,
    /// The plan whose answers were printed last.
    asked: Option<PlanId>,
    /// The question which model writes a summary that was printed last.
    choice: Option<SummaryChoiceId>,
}

impl PlainSink {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Lines that became final in `view` since the last call; each row is
    /// returned exactly once unless the transcript has to be replayed.
    pub(crate) fn lines(&mut self, view: Option<&SessionView>) -> Vec<String> {
        let advance = self
            .committer
            .advance(view, WrapWidth::Unbounded, usize::MAX);
        let mut lines = Vec::new();
        if advance.clear() {
            lines.push(String::from(REPLAY_MARKER));
        }
        lines.extend(advance.history().iter().map(|row| row.text().to_owned()));
        if let Some(view) = view {
            for (turn, call, approval) in active_approvals(view) {
                if self.prompted.insert(approval.id) {
                    lines.push(prompt_line(view, turn, call, approval));
                }
            }
            if let Some(plan) = client_present::plan_waiting(view)
                && self.asked.replace(plan.id) != Some(plan.id)
            {
                lines.push(plan_line(view, plan.id));
            }
            if let Some(choice) = client_present::choice_open(view)
                && self.choice != Some(choice)
                && let Some(asked) = view.choices.get(choice)
            {
                self.choice = Some(choice);
                lines.push(choice_line(view, &asked.question));
            }
        }
        lines
    }
}

/// How to answer the plan that waits.
fn plan_line(view: &SessionView, plan: PlanId) -> String {
    let session = view.session.id();
    format!(
        "{}: `hn-code plans accept {plan} --session {session} --start here|fresh` or `hn-code plans reject {plan} --session {session}`",
        client_present::plan_ready()
    )
}

/// Says that a summary has to be written first and how to see and answer the question.
fn choice_line(view: &SessionView, question: &ChoiceQuestion) -> String {
    let session = view.session.id();
    let why = client_present::choice_reason(&question.new.model);
    let why = tui_inline::sanitize(&why);
    format!(
        "{}. {why}: `hn-code sessions summary-choice show {session}` prints what each answer means",
        client_present::choice_waiting()
    )
}

/// Waiting approvals of the active branch in request order, script calls included.
fn active_approvals(
    view: &SessionView,
) -> impl Iterator<Item = (&TurnView, &ToolCallView, &ApprovalView)> {
    view.pending_approvals()
        .filter(|(turn, ..)| view.active_path.contains(&turn.id))
}

/// The 1-based source line of the script a call was made at; a hint.
fn script_line(turn: &TurnView, call: &ToolCallView) -> Option<u32> {
    let ToolOrigin::Script {
        parent,
        line_hint: Some(hint),
        ..
    } = &call.origin
    else {
        return None;
    };
    client_present::call_line(turn.tool_call(*parent)?, *hint).map(|(line, _)| line)
}

fn prompt_line(
    view: &SessionView,
    turn: &TurnView,
    call: &ToolCallView,
    approval: &ApprovalView,
) -> String {
    let session = view.session.id();
    let (args, note) = match &call.args {
        ContentView::Inline(text) => (text, String::new()),
        ContentView::Blob { preview, .. } => (
            preview,
            format!(
                " ({}; `hn-code approvals --session {session} --full` prints them all)",
                client_present::incomplete_args().to_lowercase()
            ),
        ),
    };
    let folder = folder_note(&call.tool, args);
    // The note on cut arguments already names the command.
    let hint = if note.is_empty() {
        format!("; `hn-code approvals --session {session} --full` prints the change")
    } else {
        String::new()
    };
    let change = change_note(&call.tool, approval.proposed_diff.as_ref(), &hint)
        .map_or_else(String::new, |note| format!(" ({note})"));
    let args = args.replace(['\n', '\r'], " ");
    let origin = match (call.origin.parent(), script_line(turn, call)) {
        (None, _) => String::new(),
        (Some(_), None) => String::from(" (from a script)"),
        (Some(_), Some(line)) => format!(" (from a script, line {line})"),
    };
    let environment = approval.environment.map_or_else(String::new, |identity| {
        format!(
            " (in environment {})",
            client_present::short_environment(identity)
        )
    });
    format!(
        "? approval {id}{origin}: {tool} {args}{note}{change}{folder}{environment} — answer with `hn-code approve {session} {id}` or `hn-code deny {session} {id}`",
        id = approval.id,
        tool = call.tool,
    )
}

/// ` (in crates/foo)` for a command that starts in a subfolder.
pub(crate) fn folder_note(tool: &str, args: &str) -> String {
    client_present::args_folder(tool, args)
        .map_or_else(String::new, |folder| format!(" ({folder})"))
}

/// What a waiting call would change, or why that is not known; `hint` follows a stored diff.
pub(crate) fn change_note(
    tool: &str,
    diff: Option<&DiffSummaryView>,
    hint: &str,
) -> Option<String> {
    if let Some(diff) = diff {
        let headline = client_present::change_headline(diff).to_lowercase();
        return Some(format!("{headline}{hint}"));
    }
    client_present::change_missing(tool, None).map(str::to_lowercase)
}

pub(crate) fn content_text(content: &ContentView) -> String {
    match content {
        ContentView::Inline(text) => text.clone(),
        ContentView::Blob { preview, .. } => preview.clone(),
    }
}

/// `view` reduced to the turns that ran `item`, for `send --wait`.
pub(crate) fn only_item(view: &SessionView, item: ItemId) -> SessionView {
    let mut view = view.clone();
    let turns: HashSet<TurnId> = view
        .turns
        .iter()
        .filter(|turn| turn.item_id == item)
        .map(|turn| turn.id)
        .collect();
    view.active_path.retain(|turn| turns.contains(turn));
    // The command prints a question it waits for itself.
    view.choices = ChoicesView::default();
    view
}

/// The turn that ran `item` and how it ended, once it has.
pub(crate) fn finished_turn(
    view: &SessionView,
    item: ItemId,
) -> Option<(&TurnView, &client_state::view::TurnFinish)> {
    view.turns
        .iter()
        .filter(|turn| turn.item_id == item)
        .find_map(|turn| match &turn.state {
            TurnState::Finished(finish) => Some((&**turn, finish)),
            TurnState::Running { .. } => None,
        })
}
