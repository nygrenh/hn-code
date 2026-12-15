//! Approvals: the inline card's answers and drafts, the global badge and the list.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{ApprovalId, SessionId};
use client_state::view::{
    Actor, ApprovalState, AttentionState, IntentFailure, PendingState, Q, Target,
};

use crate::model::Model;

pub(crate) use card::{CardCx, card};
pub(crate) use list::badge_text;
pub(crate) use list::{badge, list, status_color};
#[cfg(test)]
pub(crate) use resolved::resolved_text;
pub(crate) use resolved::{caption_color, resolution};
pub(crate) use rule::{MatcherKind, RuleDraft};

mod card;
mod list;
mod resolved;
mod rule;
mod update;

/// One approval of one session.
pub(crate) type Key = (Q<SessionId>, ApprovalId);

/// Deny reasons are cut to this many bytes, the master's bound.
pub(crate) const MAX_REASON: usize = 1024;

/// A direct Activity answer has no transcript editor or remembered rule.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ActivityAnswer {
    Approve,
    Deny,
}

/// Approval card events.
#[derive(Clone, Debug)]
pub(crate) enum ApprovalMsg {
    /// Approves once.
    Approve(Key),
    /// Answers an approval still present in Activity.
    Activity(Key, ActivityAnswer),
    /// Opens the remember editor with the suggested rule.
    Remember(Key),
    /// Picks the remember rule's matcher.
    Matcher(Key, MatcherKind),
    /// Edits the selected matcher's text.
    MatcherText(Key, String),
    /// Approves and adds the edited rule.
    ApproveRemembered(Key),
    /// Opens the deny reason editor.
    DenyOpen(Key),
    /// Edits the deny reason.
    DenyReason(Key, String),
    /// Denies with the typed reason, possibly empty.
    Deny(Key),
    /// Closes an open editor.
    Cancel(Key),
}

/// What an open card is editing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Draft {
    /// Approve and remember this rule.
    Remember(RuleDraft),
    /// Deny with this reason.
    Deny(String),
}

/// How this window's own answer ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Answer {
    /// The master took it.
    Won,
    /// Another client, a stop, a timeout or a restart answered first.
    Late {
        /// The state it was resolved to.
        state: ApprovalState,
        /// Who resolved it.
        by: Option<Actor>,
    },
}

pub(crate) fn target((session, approval): Key) -> Target {
    Target::Approval(Q::new(session.master(), approval))
}

pub(crate) fn answer(model: &Model, key: Key) -> Option<Answer> {
    match &model.outcome_for(target(key))?.result {
        Ok(()) => Some(Answer::Won),
        Err(IntentFailure::ApprovalResolved { state, by }) => Some(Answer::Late {
            state: *state,
            by: *by,
        }),
        Err(_) => None,
    }
}

/// The latest Activity transition takes precedence over an older transcript card
/// when it identifies the same resolved approval.
fn waiting(model: &Model, (session, approval): Key) -> bool {
    if let Some(entry) = model
        .attention
        .entries
        .iter()
        .find(|entry| entry.session == session)
    {
        if entry
            .resolved
            .is_some_and(|resolved| resolved.approval == approval)
        {
            return false;
        }
        if let AttentionState::AwaitingApproval {
            approval: current, ..
        } = &entry.state
        {
            return *current == approval;
        }
    }
    model.transcript(session).is_some_and(|view| {
        view.pending_approvals()
            .any(|(_, _, pending)| pending.id == approval)
    })
}

fn pending_text(state: &PendingState) -> &'static str {
    match state {
        PendingState::InFlight => "Answering…",
        PendingState::Queued => "Answer waiting to send",
        PendingState::Uncertain => "Waiting for confirmation",
        PendingState::Conflict(_) => "The answer conflicts with a newer change",
    }
}

fn answer_text(model: &Model, session: Q<SessionId>, answer: Answer) -> String {
    match answer {
        Answer::Won => "Answered by this device".into(),
        Answer::Late { state, by } => format!(
            "{} by {} · answered elsewhere first",
            client_present::approval_state(state).headline,
            actor_text(model, session.master(), by, false)
        ),
    }
}

/// Who resolved an approval; `here` when this window's answer won.
pub(crate) fn actor_text(
    model: &Model,
    master: client_state::re_exports::MasterId,
    by: Option<Actor>,
    here: bool,
) -> String {
    match by {
        _ if here => "this device".into(),
        Some(Actor::Device(device)) => model.device_label(master, device),
        Some(Actor::Master) => "the master".into(),
        None => "another device".into(),
    }
}

/// `reason` cut to [`MAX_REASON`] bytes at a character boundary.
pub(crate) fn clamp_reason(mut reason: String) -> String {
    if reason.len() > MAX_REASON {
        let mut end = MAX_REASON;
        while !reason.is_char_boundary(end) {
            end -= 1;
        }
        reason.truncate(end);
    }
    reason
}

/// Waiting approvals across every master.
pub(crate) fn count(model: &Model) -> usize {
    client_state::view::AttentionSummary::of(&model.attention).awaiting_approval
}
