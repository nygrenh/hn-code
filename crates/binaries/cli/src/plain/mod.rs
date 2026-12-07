//! Sinks for non-terminal output: final transcript rows as text, or NDJSON.
//! Both print each transcript unit once, in active-branch order.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::HashSet;

use client_state::re_exports::{ApprovalId, ItemId, TurnId};
use client_state::view::{
    ApprovalView, ContentView, SessionView, ToolCallView, TurnState, TurnView,
};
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
            let pending = view.active_turns().flat_map(|turn| {
                turn.tool_calls().filter_map(|call| {
                    call.approval
                        .as_ref()
                        .filter(|approval| approval.is_pending())
                        .map(|approval| (call, approval))
                })
            });
            for (call, approval) in pending {
                if self.prompted.insert(approval.id) {
                    lines.push(prompt_line(view, call, approval));
                }
            }
        }
        lines
    }
}

fn prompt_line(view: &SessionView, call: &ToolCallView, approval: &ApprovalView) -> String {
    let session = view.session.id();
    let args = approval
        .args_preview
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "? approval {id}: {tool} {args} — answer with `hn-code approve {session} {id}` or `hn-code deny {session} {id}`",
        id = approval.id,
        tool = call.tool,
    )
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
