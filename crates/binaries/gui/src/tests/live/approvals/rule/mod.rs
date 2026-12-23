//! The remember choice: only what the master offers.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::view::{AllowRule, RuleMatcher, ToolEffect, TranscriptEntry};

use crate::app::{App, Message};
use crate::approvals::{ApprovalMsg, RuleChoice};

use super::super::{connected, pending_approval};
use super::{respond, send};

fn rule(matcher: RuleMatcher) -> AllowRule {
    AllowRule {
        tool: "run_command".into(),
        effect: ToolEffect::RunProcess,
        matcher,
        environment: None,
    }
}

#[test]
fn a_choice_sends_an_offer_unchanged_and_ignores_others() {
    let offers = vec![
        rule(RuleMatcher::ArgvPrefix(vec!["cargo".into(), "fmt".into()])),
        rule(RuleMatcher::Any),
    ];
    let mut choice = RuleChoice::new(offers.clone()).unwrap();
    assert_eq!(choice.rule(), offers.first());
    choice.pick(1);
    assert_eq!(choice.rule(), offers.get(1));
    choice.pick(2);
    assert_eq!(choice.picked(), 1, "no such offer");
    assert!(RuleChoice::new(Vec::new()).is_none());
}

/// Replaces what the master offers for the demo approval.
fn offer(app: &mut App, offers: &[AllowRule]) {
    let mut model = (*app.model).clone();
    for view in model.transcripts.values_mut() {
        for turn in &mut Arc::make_mut(view).turns {
            for entry in &mut Arc::make_mut(turn).entries {
                if let TranscriptEntry::Tool(call) = entry
                    && let Some(approval) = &mut call.approval
                {
                    approval.remember_scopes = offers.to_vec();
                }
            }
        }
    }
    drop(app.update(Message::Snapshot(Arc::new(model))));
}

#[test]
fn without_an_offer_nothing_can_be_remembered() {
    let (mut app, recorder) = connected();
    offer(&mut app, &[]);
    let key = pending_approval(&app);
    send(&mut app, ApprovalMsg::Remember(key));
    assert!(app.layers.approval_draft(key).is_none());
    send(&mut app, ApprovalMsg::ApproveRemembered(key));
    assert!(respond(&recorder.take()).is_empty());
}
