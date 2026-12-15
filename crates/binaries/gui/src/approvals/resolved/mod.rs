//! The line under a resolved approval: outcome, reason and who answered first.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Type;

use client_state::re_exports::SessionId;
use client_state::view::{ApprovalCardState, ApprovalOutcome, ApprovalView, Q};
use iced::{Color, Element};

use crate::app::Message;
use crate::model::Model;
use crate::ui::Ctx;

use super::{Answer, actor_text};

/// What a resolved card says: outcome, reason and who answered first.
pub(crate) fn resolved_text(
    model: &Model,
    session: Q<SessionId>,
    a: &ApprovalView,
    answer: Option<Answer>,
) -> Option<String> {
    let ApprovalCardState::Resolved(r) = &a.state else {
        return None;
    };
    let what = client_present::approval_outcome(r.outcome).headline;
    let won = answer == Some(Answer::Won);
    let mut text = format!(
        "{what} by {}",
        actor_text(model, session.master(), Some(r.by), won)
    );
    if let Some(reason) = r.reason.as_deref().filter(|s| !s.is_empty()) {
        text.push_str(": ");
        text.push_str(reason);
    }
    if r.remember_rule.is_some() {
        text.push_str(" · rule remembered");
    }
    if matches!(answer, Some(Answer::Late { .. })) {
        text.push_str(" · answered elsewhere first");
    }
    Some(text)
}

/// The line under a resolved approval.
pub(crate) fn resolution<'a>(
    l: Ctx,
    model: &Model,
    session: Q<SessionId>,
    a: &'a ApprovalView,
) -> Option<Element<'a, Message>> {
    let p = l.pal;
    let text = resolved_text(model, session, a, super::answer(model, (session, a.id)))?;
    let color: Color = match &a.state {
        ApprovalCardState::Resolved(r) if r.outcome == ApprovalOutcome::Approved => p.green,
        ApprovalCardState::Resolved(r) if r.outcome == ApprovalOutcome::Denied => p.red,
        ApprovalCardState::Pending | ApprovalCardState::Resolved(_) => p.faint,
    };
    Some(l.label(text, Type::Caption, color).into())
}
