//! What needs the user: the approval to prompt for and how a notification shows.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::re_exports::{ApprovalId, SessionId, ToolOrigin};
use client_state::view::{
    ContentView, Notification, NotifyKind, Q, SessionView, ToolCallView, TurnView,
};
use tui_inline::{ApprovalRequest, ArgsState, ScriptOrigin};

use super::args::{ArgsRead, Known};
use super::render::PendingApproval;
use crate::approval::remember_text;

/// How a notification is presented.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Alert {
    /// Ring the terminal bell.
    pub(crate) bell: bool,
    /// A notice line, for a session other than the shown one.
    pub(crate) notice: Option<String>,
}

/// Bell for approvals, questions, plans and ended or failed turns; a notice when the session is
/// not the one on screen.
pub(crate) fn alert(notification: &Notification, shown: Q<SessionId>) -> Alert {
    let bell = match &notification.kind {
        NotifyKind::AwaitingApproval { .. }
        | NotifyKind::AwaitingChoice { .. }
        | NotifyKind::PlanReady { .. }
        | NotifyKind::TurnFinished { .. }
        | NotifyKind::TurnFailed { .. } => true,
        NotifyKind::Interrupted { .. } => false,
    };
    let notice = (notification.session != shown).then(|| {
        let wording = client_present::notification(notification);
        let mut text = format!(
            "session {}: {}",
            notification.session.id(),
            wording.headline(client_present::Case::Lower)
        );
        if let Some(detail) = wording.detail {
            text.push_str(". ");
            text.push_str(&detail);
        }
        text
    });
    Alert { bell, notice }
}

/// Longest exact arguments the prompt lays out; more never fits a terminal.
const MAX_SHOWN_ARGS: usize = 16 * 1024;

/// The pending call the prompt is about: `selected` while it waits, else the oldest.
pub(crate) fn focused(
    view: &SessionView,
    selected: Option<ApprovalId>,
) -> Option<(usize, &TurnView, &ToolCallView)> {
    let mut oldest = None;
    for (index, (turn, call, approval)) in view.pending_approvals().enumerate() {
        if selected.is_none_or(|id| id == approval.id) {
            return Some((index, turn, call));
        }
        oldest.get_or_insert((index, turn, call));
    }
    oldest
}

/// The approval after `selected` in request order, from the start again after the last.
pub(crate) fn next_approval(
    view: &SessionView,
    selected: Option<ApprovalId>,
) -> Option<ApprovalId> {
    let (index, ..) = focused(view, selected)?;
    let mut ids = view.pending_approvals().map(|(_, _, approval)| approval.id);
    let first = ids.next()?;
    Some(ids.nth(index).unwrap_or(first))
}

/// The waiting approvals of the script that made the call of `approval`, oldest first.
pub(crate) fn script_approvals(view: &SessionView, approval: ApprovalId) -> Vec<ApprovalId> {
    let parent = view
        .pending_approvals()
        .find(|(_, _, candidate)| candidate.id == approval)
        .and_then(|(_, call, _)| call.origin.parent());
    let Some(parent) = parent else {
        return Vec::new();
    };
    view.pending_approvals()
        .filter(|(_, call, _)| call.origin.parent() == Some(parent))
        .map(|(_, _, approval)| approval.id)
        .collect()
}

/// Where in its script a call was made; `None` for a call of the model itself.
pub(crate) fn script_origin(turn: &TurnView, call: &ToolCallView) -> Option<ScriptOrigin> {
    let ToolOrigin::Script {
        parent, line_hint, ..
    } = &call.origin
    else {
        return None;
    };
    let line = line_hint.and_then(|hint| client_present::call_line(turn.tool_call(*parent)?, hint));
    Some(ScriptOrigin::new(line))
}

/// The prompt for the focused approval of `view`, with its suggested allow-rule.
pub(crate) fn pending_approval(
    view: &SessionView,
    selected: Option<ApprovalId>,
    read: Option<&ArgsRead>,
) -> Option<PendingApproval> {
    let (index, turn, call) = focused(view, selected)?;
    let approval = call.approval.as_ref()?;
    let rule = call.suggested_rule();
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let mut request = ApprovalRequest::new(approval).with_queue(
        count(index.saturating_add(1)),
        count(view.pending_approval_index.len()),
    );
    let read = read.filter(|read| read.approval() == approval.id);
    if let Some(change) = read.and_then(ArgsRead::change) {
        request = request.with_change(change.clone());
    }
    let known = match &call.args {
        ContentView::Inline(text) => Some(Known::Exact(text)),
        ContentView::Blob { .. } => read.and_then(ArgsRead::known),
    };
    request = match known {
        Some(Known::Exact(text)) if text.len() <= MAX_SHOWN_ARGS => {
            request.with_exact_args(text.to_owned())
        }
        Some(Known::Exact(text)) => {
            let cut = text.floor_char_boundary(MAX_SHOWN_ARGS);
            request
                .with_exact_args(text.get(..cut).unwrap_or_default().to_owned())
                .with_args_state(ArgsState::Incomplete)
        }
        Some(Known::Reading) => request.with_args_state(ArgsState::Reading),
        Some(Known::Unavailable) => request.with_args_state(ArgsState::Unavailable),
        None => request.with_args_state(ArgsState::Incomplete),
    };
    if let Some(script) = script_origin(turn, call) {
        request = request.with_script(script);
    }
    if let Some(rule) = &rule {
        request = request.with_remember(remember_text(rule));
    }
    Some(PendingApproval { request, rule })
}
