//! Which waiting approvals are on screen, and moving through them.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::HashMap;
use std::ops::Range;

use client_state::re_exports::{SessionId, ToolCallId};
use client_state::view::{
    ApprovalDecision, AttentionState, ContentView, DiffSummaryView, Q, ToolCallView,
};
use iced::Task;

use crate::app::{App, Message};

use super::{Exact, ExactArgs, Key};

/// Approval cards built at once under one script.
pub(crate) const MAX_SHOWN: usize = 3;

/// A tool call of one session.
pub(crate) type CallKey = (Q<SessionId>, ToolCallId);

/// Where the user is among the waiting approvals.
#[derive(Debug, Default)]
pub(crate) struct ApprovalsUi {
    pub(super) exact: HashMap<Key, Exact>,
    /// The requested sequence each script's cards start from.
    from: HashMap<CallKey, u64>,
    /// The card the keyboard moved to last, with its requested sequence.
    focused: Option<(Key, u64)>,
}

impl ApprovalsUi {
    pub(crate) fn exact(&self, key: Key) -> Option<&Exact> {
        self.exact.get(&key)
    }

    /// Why `call` cannot be allowed yet: its change or complete arguments were not shown.
    pub(super) fn unread(&self, key: Key, call: &ToolCallView) -> Option<&'static str> {
        let diff = call
            .approval
            .as_ref()
            .and_then(|a| a.proposed_diff.as_ref());
        let held = matches!(call.args, ContentView::Inline(_));
        if held && diff.is_none() {
            return None;
        }
        match self.exact.get(&key) {
            Some(Exact::Ready(_)) => None,
            // The card shows the inline text in place of the diff.
            Some(Exact::Failed) if held => None,
            Some(Exact::Failed) => Some(client_present::args_unavailable()),
            Some(exact) if !exact.awaits_diff() => Some(client_present::fetching_args()),
            None if diff.is_none() => Some(client_present::fetching_args()),
            Some(_) | None => Some(client_present::reading_change()),
        }
    }

    /// Shows the diff `text` on the card of `key` without reading it, for samples.
    pub(crate) fn show_sample(&mut self, key: Key, summary: &DiffSummaryView, text: &str) {
        if let Some(exact) = ExactArgs::proposed(summary, text) {
            self.exact
                .insert(key, Exact::Ready(std::sync::Arc::new(exact)));
        }
    }

    /// Leaves the card of `key` as after a failed read.
    #[cfg(test)]
    pub(crate) fn fail_sample(&mut self, key: Key) {
        self.exact.insert(key, Exact::Failed);
    }

    pub(crate) const fn focused(&self) -> Option<Key> {
        match self.focused {
            Some((key, _)) => Some(key),
            None => None,
        }
    }

    /// The part of a script's `waiting` sequences on screen.
    pub(crate) fn window(&self, script: CallKey, waiting: &[u64]) -> Range<usize> {
        let from = self.from.get(&script).copied().unwrap_or_default();
        // Past the last one it starts over, so answering never empties the view.
        let start = waiting.iter().position(|seq| *seq >= from).unwrap_or(0);
        start..waiting.len().min(start.saturating_add(MAX_SHOWN))
    }
}

/// The id of a card's first answer.
pub(crate) fn allow_id((session, approval): Key) -> String {
    format!(
        "approval-allow:{}:{}:{approval}",
        session.master(),
        session.id()
    )
}

impl App {
    /// Whether `key` is known only from beyond the verified conversation.
    pub(super) fn is_ahead(&self, (session, approval): Key) -> bool {
        self.model
            .transcript(session)
            .and_then(|view| view.ahead.as_deref())
            .is_some_and(|ahead| ahead.approvals.iter().any(|ask| ask.id == approval))
    }

    /// The call `key` asks about, while it waits.
    pub(crate) fn approval_call(&self, (session, approval): Key) -> Option<&ToolCallView> {
        self.model
            .transcript(session)?
            .pending_approvals()
            .find(|(_, _, pending)| pending.id == approval)
            .map(|(_, call, _)| call)
    }

    /// The approvals whose cards are built, oldest first.
    pub(crate) fn shown_approvals(&self, session: Q<SessionId>) -> Vec<Key> {
        let Some(view) = self.model.transcript(session) else {
            return Vec::new();
        };
        let mut scripts: HashMap<ToolCallId, Vec<(u64, Key)>> = HashMap::new();
        let mut shown = Vec::new();
        for (_, call, approval) in view.pending_approvals() {
            let key = (session, approval.id);
            match call.origin.parent() {
                Some(script) => scripts
                    .entry(script)
                    .or_default()
                    .push((approval.requested_seq, key)),
                None => shown.push((approval.requested_seq, key)),
            }
        }
        for (script, waiting) in scripts {
            let seqs: Vec<u64> = waiting.iter().map(|(seq, _)| *seq).collect();
            let window = self.approvals.window((session, script), &seqs);
            shown.extend(waiting.get(window).unwrap_or_default());
        }
        shown.sort_unstable_by_key(|(seq, _)| *seq);
        shown.into_iter().map(|(_, key)| key).collect()
    }

    /// Shows a script's cards from `seq` on.
    pub(super) fn approvals_from(&mut self, script: CallKey, seq: u64) {
        self.approvals.from.insert(script, seq);
    }

    /// Whether anything waits, in this session or on any master.
    pub(crate) fn has_approvals(&self) -> bool {
        let here = self.active.and_then(|id| self.model.transcript(id));
        here.is_some_and(|view| view.pending_approvals().next().is_some())
            || super::count(&self.model) > 0
    }

    /// Moves the keyboard to what waits for the user: approvals first, then a
    /// question in another session, then a plan.
    pub(super) fn next_waiting(&mut self) -> Task<Message> {
        if self.waiting_plan().is_some() && !self.approval_waits() {
            return self.next_plan();
        }
        if let Some(task) = self.next_approval() {
            return task;
        }
        match self.choice_elsewhere() {
            Some(session) => self.update(Message::SelectSession(session)),
            None => self.next_plan(),
        }
    }

    /// Whether the open session asks for an approval, which comes before its plan.
    fn approval_waits(&self) -> bool {
        self.active
            .and_then(|session| self.next_in(session))
            .is_some()
    }

    /// Moves the keyboard to the next unanswered approval, in this session first.
    fn next_approval(&mut self) -> Option<Task<Message>> {
        let here = self.active.and_then(|session| self.next_in(session));
        let elsewhere = || {
            self.model.attention.awaiting_approval().find_map(|entry| {
                let AttentionState::AwaitingApproval { approval, .. } = &entry.state else {
                    return None;
                };
                let key = (entry.session, *approval);
                (Some(entry.session) != self.active && self.unanswered(key))
                    .then_some(entry.session)
            })
        };
        let Some((key, script, seq)) = here else {
            let session = elsewhere()?;
            return Some(self.update(Message::SelectSession(session)));
        };
        self.approvals.focused = Some((key, seq));
        if let Some(script) = script {
            self.approvals_from((key.0, script), seq);
        }
        Some(crate::ui::focus_control(allow_id(key)))
    }

    fn next_in(&self, session: Q<SessionId>) -> Option<(Key, Option<ToolCallId>, u64)> {
        let after = self
            .approvals
            .focused
            .filter(|((focused, _), _)| *focused == session)
            .map(|(_, seq)| seq);
        let view = self.model.transcript(session)?;
        let mut open = view
            .pending_approvals()
            .map(|(_, call, approval)| {
                let key = (session, approval.id);
                (key, call.origin.parent(), approval.requested_seq)
            })
            .filter(|(key, ..)| self.unanswered(*key));
        let first = open.next()?;
        let next = after.and_then(|after| {
            std::iter::once(first)
                .chain(open)
                .find(|(_, _, seq)| *seq > after)
        });
        Some(next.unwrap_or(first))
    }

    /// Whether the user can still answer `key`.
    pub(crate) fn unanswered(&self, key: Key) -> bool {
        self.model.pending_for(super::target(key)).is_none()
            && super::answer(&self.model, key).is_none()
            && super::waiting(&self.model, key)
    }

    /// Refuses every waiting call of `script`, each on its own, until one cannot be sent.
    pub(super) fn deny_script(&mut self, (session, script): CallKey) {
        let Some(view) = self.model.transcript(session) else {
            return;
        };
        let keys: Vec<Key> = view
            .pending_approvals()
            .filter(|(_, call, _)| call.origin.parent() == Some(script))
            .map(|(_, _, approval)| (session, approval.id))
            .filter(|key| self.unanswered(*key))
            .collect();
        for key in keys {
            let deny = ApprovalDecision::Deny {
                reason: String::new(),
            };
            if !self.respond(key, deny, None) {
                return;
            }
        }
    }
}
