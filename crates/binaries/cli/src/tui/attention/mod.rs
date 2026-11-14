//! What needs the user: the approval to prompt for and how a notification shows.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::re_exports::SessionId;
use client_state::view::{Notification, NotifyKind, Q, SessionView};
use tui_inline::ApprovalRequest;

use super::render::PendingApproval;
use crate::approval::{format_rule, suggest_rule};

/// How a notification is presented.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Alert {
    /// Ring the terminal bell.
    pub(crate) bell: bool,
    /// A notice line, for a session other than the shown one.
    pub(crate) notice: Option<String>,
}

/// Bell for approvals and ended or failed turns; a notice when the session is
/// not the one on screen.
pub(crate) fn alert(notification: &Notification, shown: Q<SessionId>) -> Alert {
    let (bell, text) = match &notification.kind {
        NotifyKind::AwaitingApproval { tool, .. } => (true, format!("awaits approval for {tool}")),
        NotifyKind::TurnFinished { .. } => (true, String::from("finished a turn")),
        NotifyKind::TurnFailed { class, .. } => (true, format!("failed a turn: {class}")),
        NotifyKind::Interrupted { .. } => (false, String::from("was interrupted")),
        _ => (false, String::from("needs attention")),
    };
    let notice = (notification.session != shown)
        .then(|| format!("session {} {text}", notification.session.id()));
    Alert { bell, notice }
}

/// The oldest pending approval of `view`, with its suggested allow-rule.
pub(crate) fn pending_approval(view: &SessionView) -> Option<PendingApproval> {
    let (_, call, approval) = view.pending_approvals().next()?;
    let rule = suggest_rule(call);
    let mut request = ApprovalRequest::new(approval);
    if let Some(rule) = &rule {
        request = request.with_remember(format_rule(rule));
    }
    Some(PendingApproval { request, rule })
}
