//! Turns approval card events into `RespondApproval` intents.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{AllowRule, ApprovalDecision, Intent, Mutation};

use crate::app::App;

use super::{ApprovalMsg, Draft, Key, RuleDraft, clamp_reason};

impl App {
    /// Applies an approval card event.
    pub(crate) fn approval_update(&mut self, msg: ApprovalMsg) {
        match msg {
            ApprovalMsg::Approve(key) => self.respond(key, ApprovalDecision::Approve, None),
            ApprovalMsg::Remember(key) => {
                if let Some(rule) = self.suggestion(key) {
                    let draft = Draft::Remember(RuleDraft::from_rule(&rule));
                    self.layers.set_approval_editor(Some((key, draft)));
                }
            }
            ApprovalMsg::Matcher(key, kind) => {
                if let Some(Draft::Remember(rule)) = self.layers.approval_draft_mut(key) {
                    rule.kind = kind;
                }
            }
            ApprovalMsg::MatcherText(key, text) => {
                if let Some(Draft::Remember(rule)) = self.layers.approval_draft_mut(key) {
                    rule.set_text(text);
                }
            }
            ApprovalMsg::ApproveRemembered(key) => {
                let rule = match self.layers.approval_draft(key) {
                    Some(Draft::Remember(draft)) => draft.rule(),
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
                    *reason = clamp_reason(text);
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
        }
    }

    /// The suggested remember rule of a pending approval in the snapshot.
    fn suggestion(&self, (session, approval): Key) -> Option<AllowRule> {
        let view = self.model.transcript(session)?;
        let (_, call, _) = view
            .pending_approvals()
            .find(|(_, _, pending)| pending.id == approval)?;
        call.suggested_rule()
    }

    fn respond(&mut self, key: Key, decision: ApprovalDecision, remember: Option<AllowRule>) {
        if self.model.pending_for(super::target(key)).is_some() {
            return;
        }
        let (session, approval) = key;
        let intent = Intent::Mutate(Mutation::RespondApproval {
            session,
            approval,
            decision,
            remember,
        });
        self.submit(intent);
    }
}
