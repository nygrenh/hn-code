//! Turns approval card events into `RespondApproval` intents.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{AllowRule, ApprovalDecision, AttentionState, Intent, Mutation};

use iced::Task;

use crate::app::{App, Message};

use super::{ActivityAnswer, ApprovalMsg, Draft, Key, MAX_REASON, RuleChoice, clamp};

impl App {
    /// Applies an approval card event.
    pub(crate) fn approval_update(&mut self, msg: ApprovalMsg) -> Task<Message> {
        match msg {
            ApprovalMsg::Approve(key) => {
                self.respond(key, ApprovalDecision::Approve, None);
            }
            ApprovalMsg::Activity(key, answer) => {
                let (session, approval) = key;
                let still_listed = self.model.attention.awaiting_approval().any(|entry| {
                    entry.session == session
                        && matches!(
                            entry.state, AttentionState::AwaitingApproval { approval: current, .. }
                                if current == approval
                        )
                });
                if still_listed {
                    let decision = match answer {
                        ActivityAnswer::Approve => ApprovalDecision::Approve,
                        ActivityAnswer::Deny => ApprovalDecision::Deny {
                            reason: String::new(),
                        },
                    };
                    self.respond(key, decision, None);
                }
            }
            ApprovalMsg::Remember(key) => {
                let choice = self
                    .approval_call(key)
                    .and_then(|call| RuleChoice::new(call.remember_offers()));
                if let Some(choice) = choice {
                    self.layers
                        .set_approval_editor(Some((key, Draft::Remember(choice))));
                }
            }
            ApprovalMsg::PickRule(key, index) => {
                if let Some(Draft::Remember(choice)) = self.layers.approval_draft_mut(key) {
                    choice.pick(index);
                }
            }
            ApprovalMsg::ApproveRemembered(key) => {
                let rule = match self.layers.approval_draft(key) {
                    Some(Draft::Remember(choice)) => choice.rule().cloned(),
                    _ => None,
                };
                if let Some(rule) = rule {
                    self.respond(key, ApprovalDecision::Approve, Some(rule));
                }
            }
            ApprovalMsg::DenyOpen(key) => {
                self.layers
                    .set_approval_editor(Some((key, Draft::Deny(String::new()))));
            }
            ApprovalMsg::DenyReason(key, text) => {
                if let Some(Draft::Deny(reason)) = self.layers.approval_draft_mut(key) {
                    *reason = clamp(text, MAX_REASON);
                }
            }
            ApprovalMsg::Deny(key) => {
                let reason = match self.layers.approval_draft(key) {
                    Some(Draft::Deny(reason)) => reason.trim().to_owned(),
                    _ => String::new(),
                };
                self.respond(key, ApprovalDecision::Deny { reason }, None);
            }
            ApprovalMsg::Cancel(key) => {
                if self.layers.approval_draft(key).is_some() {
                    self.layers.set_approval_editor(None);
                }
            }
            ApprovalMsg::Next => return self.next_waiting(),
            ApprovalMsg::ShowFrom(script, seq) => self.approvals_from(script, seq),
            ApprovalMsg::DenyScript(script) => self.deny_script(script),
            ApprovalMsg::ExactParsed(key, parsed) => self.exact_parsed(key, parsed),
            ApprovalMsg::ReadExact(key) => {
                self.approvals.exact.remove(&key);
            }
        }
        self.exact_sync();
        Task::none()
    }

    /// Answers `key` if it still waits; returns whether the answer was sent.
    pub(super) fn respond(
        &mut self,
        key: Key,
        decision: ApprovalDecision,
        remember: Option<AllowRule>,
    ) -> bool {
        let unread = || {
            self.approval_call(key)
                .and_then(|call| self.approvals.unread(key, call))
        };
        let unseen = || unread().is_some() || self.is_ahead(key);
        if !self.unanswered(key) || decision == ApprovalDecision::Approve && unseen() {
            return false;
        }
        let (session, approval) = key;
        let intent = Intent::Mutate(Mutation::RespondApproval {
            session,
            approval,
            decision,
            remember,
        });
        self.submit(intent)
    }
}
