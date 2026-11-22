//! Turns approval card events into `RespondApproval` intents.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{AllowRule, ApprovalDecision, Intent, Mutation};

use crate::app::{App, Pending};

use super::{ApprovalMsg, Draft, Key, RuleDraft, clamp_reason, suggest_rule};

impl App {
    /// Applies an approval card event.
    pub(crate) fn approval_update(&mut self, msg: ApprovalMsg) {
        match msg {
            ApprovalMsg::Approve(key) => self.respond(key, ApprovalDecision::Approve, None),
            ApprovalMsg::Remember(key) => {
                if let Some(rule) = self.suggestion(key) {
                    let draft = Draft::Remember(RuleDraft::from_rule(&rule));
                    self.approvals.drafts.insert(key, draft);
                }
            }
            ApprovalMsg::Matcher(key, kind) => {
                if let Some(Draft::Remember(rule)) = self.approvals.drafts.get_mut(&key) {
                    rule.kind = kind;
                }
            }
            ApprovalMsg::MatcherText(key, text) => {
                if let Some(Draft::Remember(rule)) = self.approvals.drafts.get_mut(&key) {
                    rule.set_text(text);
                }
            }
            ApprovalMsg::ApproveRemembered(key) => {
                let rule = match self.approvals.drafts.get(&key) {
                    Some(Draft::Remember(draft)) => draft.rule(),
                    _ => None,
                };
                if let Some(rule) = rule {
                    self.respond(key, ApprovalDecision::Approve, Some(rule));
                }
            }
            ApprovalMsg::DenyOpen(key) => {
                self.approvals
                    .drafts
                    .insert(key, Draft::Deny(String::new()));
            }
            ApprovalMsg::DenyReason(key, text) => {
                if let Some(Draft::Deny(reason)) = self.approvals.drafts.get_mut(&key) {
                    *reason = clamp_reason(text);
                }
            }
            ApprovalMsg::Deny(key) => {
                let reason = match self.approvals.drafts.get(&key) {
                    Some(Draft::Deny(reason)) => reason.trim().to_owned(),
                    _ => String::new(),
                };
                self.respond(key, ApprovalDecision::Deny { reason }, None);
            }
            ApprovalMsg::Cancel(key) => drop(self.approvals.drafts.remove(&key)),
        }
    }

    /// The suggested remember rule of a pending approval in the snapshot.
    fn suggestion(&self, (session, approval): Key) -> Option<AllowRule> {
        let view = self.model.transcript(session)?;
        let (_, call, _) = view
            .pending_approvals()
            .find(|(_, _, pending)| pending.id == approval)?;
        suggest_rule(call)
    }

    fn respond(&mut self, key: Key, decision: ApprovalDecision, remember: Option<AllowRule>) {
        if self.approvals.responding(key) {
            return;
        }
        let (session, approval) = key;
        let intent = Intent::Mutate(Mutation::RespondApproval {
            session,
            approval,
            decision,
            remember,
        });
        if self.submit(intent, Pending::Respond(session, approval)) {
            self.approvals.responding.insert(key);
        }
    }
}
