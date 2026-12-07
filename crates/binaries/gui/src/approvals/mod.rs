//! Approvals: the inline card's answers and drafts, the global badge and the list.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::HashMap;

use client_state::re_exports::{ApprovalId, SessionId};
use client_state::view::{Actor, ApprovalState, IntentFailure, Q, Target};

use crate::model::Model;

pub(crate) use card::{CardCx, card};
#[cfg(test)]
pub(crate) use list::badge_text;
pub(crate) use list::{badge, list};
pub(crate) use resolved::resolution;
#[cfg(test)]
pub(crate) use resolved::resolved_text;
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

/// Approval card events.
#[derive(Clone, Debug)]
pub(crate) enum ApprovalMsg {
    /// Approves once.
    Approve(Key),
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

/// Open approval editors.
#[derive(Clone, Debug, Default)]
pub(crate) struct Approvals {
    drafts: HashMap<Key, Draft>,
}

impl Approvals {
    /// The open editor of `key`.
    pub(crate) fn draft(&self, key: Key) -> Option<&Draft> {
        self.drafts.get(&key)
    }

    /// Drops editors of approvals no longer pending.
    pub(crate) fn prune(&mut self, model: &Model) {
        let pending = |key: &Key| {
            model.transcript(key.0).is_none_or(|view| {
                view.pending_approvals()
                    .any(|(_, _, pending)| pending.id == key.1)
            })
        };
        self.drafts.retain(|key, _| pending(key));
    }
}

/// Who resolved an approval; `here` when this window's answer won.
pub(crate) fn actor_text(by: Option<Actor>, here: bool) -> String {
    match by {
        _ if here => "this device".into(),
        Some(Actor::Device(device)) => format!("device {device}"),
        Some(Actor::Master) => "the master".into(),
        None => "another client".into(),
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
