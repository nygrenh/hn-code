//! Approvals: the inline card's answers and drafts, the global badge and the list.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::{HashMap, HashSet, VecDeque};

use client_state::re_exports::{ApprovalId, SessionId};
use client_state::view::{Actor, ApprovalState, IntentFailure, Q};

use crate::model::Model;

pub(crate) use card::{CardCx, card};
#[cfg(test)]
pub(crate) use list::badge_text;
pub(crate) use list::{badge, list};
pub(crate) use resolved::resolution;
#[cfg(test)]
pub(crate) use resolved::resolved_text;
#[cfg(test)]
pub(crate) use rule::simple_argv;
pub(crate) use rule::{MatcherKind, RuleDraft, suggest_rule};

mod card;
mod list;
mod resolved;
mod rule;
mod update;

/// One approval of one session.
pub(crate) type Key = (Q<SessionId>, ApprovalId);

/// Answers remembered for the "who won" line; the oldest is forgotten first.
pub(crate) const MAX_ANSWERS: usize = 256;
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

/// Approval UI state: answers in flight, open editors and own outcomes.
#[derive(Clone, Debug, Default)]
pub(crate) struct Approvals {
    responding: HashSet<Key>,
    drafts: HashMap<Key, Draft>,
    answers: HashMap<Key, Answer>,
    order: VecDeque<Key>,
}

impl Approvals {
    /// Whether an answer to `key` is in flight.
    pub(crate) fn responding(&self, key: Key) -> bool {
        self.responding.contains(&key)
    }

    /// Whether no answer is in flight.
    #[cfg(test)]
    pub(crate) fn idle(&self) -> bool {
        self.responding.is_empty()
    }

    /// The open editor of `key`.
    pub(crate) fn draft(&self, key: Key) -> Option<&Draft> {
        self.drafts.get(&key)
    }

    /// How this window's answer to `key` ended, when it sent one.
    pub(crate) fn answer(&self, key: Key) -> Option<Answer> {
        self.answers.get(&key).copied()
    }

    /// Records the outcome of an answer sent here; returns the notice to show.
    pub(crate) fn finished(&mut self, key: Key, failure: Option<&IntentFailure>) -> Option<String> {
        self.responding.remove(&key);
        let (answer, notice) = match failure {
            None => (Answer::Won, None),
            Some(IntentFailure::ApprovalResolved { state, by }) => (
                Answer::Late {
                    state: *state,
                    by: *by,
                },
                Some(format!(
                    "The approval was already answered: {state} by {}",
                    actor_text(*by, false)
                )),
            ),
            Some(other) => return Some(format!("Answer not sent: {other}")),
        };
        self.drafts.remove(&key);
        if self.answers.insert(key, answer).is_none() {
            self.order.push_back(key);
        }
        while self.order.len() > MAX_ANSWERS {
            if let Some(old) = self.order.pop_front() {
                self.answers.remove(&old);
            }
        }
        notice
    }

    /// Drops in-flight marks and editors of approvals no longer pending in `model`.
    pub(crate) fn prune(&mut self, model: &Model) {
        let pending = |key: &Key| {
            model.transcript(key.0).is_none_or(|view| {
                view.pending_approvals()
                    .any(|(_, _, pending)| pending.id == key.1)
            })
        };
        self.responding.retain(pending);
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
    model.awaiting.len()
}
