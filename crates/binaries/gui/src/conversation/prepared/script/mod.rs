//! What a script card shows of its calls in flight, sorted off the UI thread.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_present::ToolKind;
use client_state::re_exports::{ToolCallId, ToolOrigin};
use client_state::view::{ContentView, ToolCallState, ToolCallView, TurnView};

/// Running calls named on a card; the rest are counted.
pub(crate) const MAX_RUNNING: usize = 6;
/// Characters kept of a running call's subject and of a hinted source line.
const MAX_SUBJECT: usize = 80;

/// A call that waits for approval.
#[derive(Debug)]
pub(crate) struct WaitingChild {
    pub(crate) call: ToolCallId,
    pub(crate) seq: u64,
    /// The source line it was asked from; a hint, not proof of the target.
    pub(crate) line: Option<String>,
    /// The line number, for a source read later.
    pub(crate) hint: Option<u32>,
}

/// A call that runs now.
#[derive(Debug)]
pub(crate) struct RunningChild {
    pub(crate) kind: ToolKind,
    /// `Running cargo test`.
    pub(crate) text: String,
}

/// One script call of a turn and its children in flight.
#[derive(Debug)]
pub(crate) struct ScriptFacts {
    pub(crate) title: String,
    pub(crate) source: Arc<str>,
    /// Whether `source` is only the start of a long call.
    pub(crate) cut: bool,
    /// By requested sequence.
    pub(crate) waiting: Vec<WaitingChild>,
    /// The first [`MAX_RUNNING`], in the order they were asked for.
    pub(crate) running: Vec<RunningChild>,
    pub(crate) more_running: u32,
}

pub(crate) fn cut(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    match line.char_indices().nth(MAX_SUBJECT) {
        Some((end, _)) => format!("{}…", line.get(..end).unwrap_or_default()),
        None => line.to_owned(),
    }
}

impl ScriptFacts {
    pub(crate) fn of(turn: &TurnView, script: &ToolCallView) -> Self {
        let whole = client_present::script_source(script);
        let source = whole.as_deref().unwrap_or(match &script.args {
            ContentView::Inline(text) => text,
            ContentView::Blob { preview, .. } => preview,
        });
        let line = |origin: &ToolOrigin| {
            let ToolOrigin::Script {
                line_hint: Some(hint),
                ..
            } = origin
            else {
                return None;
            };
            let (line, text) = client_present::script_line(whole.as_deref()?, *hint)?;
            Some(format!("Line {line}: {}", cut(text)))
        };
        let mut waiting = Vec::new();
        let mut running = Vec::new();
        for child in turn.children(script.id) {
            if let Some(approval) = child.approval.as_ref().filter(|a| a.is_pending()) {
                waiting.push(WaitingChild {
                    call: child.id,
                    seq: approval.requested_seq,
                    line: line(&child.origin),
                    hint: match child.origin {
                        ToolOrigin::Script { line_hint, .. } => line_hint,
                        ToolOrigin::Model { .. } => None,
                    },
                });
            } else if matches!(child.state, ToolCallState::Running { .. }) {
                running.push(child);
            }
        }
        waiting.sort_unstable_by_key(|child| child.seq);
        running.sort_unstable_by_key(|child| child.origin.ordinal());
        let more = running.len().saturating_sub(MAX_RUNNING);
        let running = running
            .into_iter()
            .take(MAX_RUNNING)
            .map(|child| {
                let kind = client_present::tool_kind(&child.tool);
                let subject = cut(&client_present::tool_subject(child));
                let verb = client_present::tool_verb(kind, false);
                RunningChild {
                    kind,
                    text: format!("{verb} {subject}").trim_end().to_owned(),
                }
            })
            .collect();
        Self {
            title: whole
                .as_deref()
                .map(client_present::script_title)
                .unwrap_or_default(),
            source: source.into(),
            cut: whole.is_none(),
            waiting,
            running,
            more_running: u32::try_from(more).unwrap_or(u32::MAX),
        }
    }
}
