//! Approval card intents, remember rules, deny reasons, who won, and the badge.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{DeviceId, Timestamp};
use client_state::view::{
    ActionOutcome, Actor, AllowRule, ApprovalCardState, ApprovalDecision, ApprovalOutcome,
    ApprovalResolution, ApprovalState, ApprovalView, Intent, IntentFailure, IntentId, IntentReply,
    IntentStatus, Mutation, MutationKind, PendingState, PendingView, RuleMatcher, ToolEffect,
    TranscriptEntry,
};

use crate::app::{App, Message};
use crate::approvals::{Answer, ApprovalMsg, Key, MAX_REASON, MatcherKind, resolved_text};

use super::{connected, pending_approval};

mod badge;
mod rule;

fn send(app: &mut App, m: ApprovalMsg) {
    drop(app.update(Message::Approval(m)));
}

fn respond(intents: &[Intent]) -> Vec<(ApprovalDecision, Option<AllowRule>)> {
    intents
        .iter()
        .filter_map(|i| match i {
            Intent::Mutate(Mutation::RespondApproval {
                decision, remember, ..
            }) => Some((decision.clone(), remember.clone())),
            _ => None,
        })
        .collect()
}

fn finish(app: &mut App, key: Key, status: IntentStatus) {
    let mut model = (*app.model).clone();
    let target = crate::approvals::target(key);
    model.test_pending.remove(&target);
    let result = match status {
        IntentStatus::Completed(_) => Ok(()),
        IntentStatus::Failed(failure) => Err(failure),
        other => panic!("expected terminal approval result, got {other:?}"),
    };
    model.test_outcomes.insert(
        target,
        ActionOutcome {
            intent: IntentId::new(1),
            kind: MutationKind::RespondApproval,
            result,
        },
    );
    drop(app.update(Message::Snapshot(Arc::new(model))));
}

/// `model` with the demo approval resolved by `by`.
fn resolved(app: &App, key: Key, by: Actor) -> Arc<crate::model::Model> {
    let mut model = (*app.model).clone();
    let view = Arc::make_mut(model.transcripts.get_mut(&key.0).unwrap());
    for turn in &mut view.turns {
        for entry in &mut Arc::make_mut(turn).entries {
            if let TranscriptEntry::Tool(call) = entry
                && let Some(card) = call.approval.as_mut()
                && card.id == key.1
            {
                card.state = ApprovalCardState::Resolved(ApprovalResolution {
                    outcome: ApprovalOutcome::Approved,
                    by,
                    reason: None,
                    remember_rule: None,
                    at: Timestamp::from_unix_millis(0).unwrap(),
                });
            }
        }
    }
    Arc::new(model)
}

fn card_of(app: &App, key: Key) -> ApprovalView {
    app.model
        .transcript(key.0)
        .unwrap()
        .turns
        .iter()
        .flat_map(|t| t.tool_calls())
        .find_map(|c| c.approval.clone().filter(|a| a.id == key.1))
        .unwrap()
}

#[test]
fn approve_sends_one_respond_approval_without_a_rule() {
    let (mut app, recorder) = connected();
    let key = pending_approval(&app);
    drop(app.view());
    send(&mut app, ApprovalMsg::Approve(key));
    let target = crate::approvals::target(key);
    Arc::make_mut(&mut app.model).test_pending.insert(
        target,
        PendingView {
            intent: IntentId::new(1),
            kind: MutationKind::RespondApproval,
            state: PendingState::Queued,
        },
    );
    send(&mut app, ApprovalMsg::Approve(key));
    assert_eq!(
        recorder.take(),
        vec![Intent::Mutate(Mutation::RespondApproval {
            session: key.0,
            approval: key.1,
            decision: ApprovalDecision::Approve,
            remember: None,
        })]
    );
    drop(app.view());
}

#[test]
fn deny_without_a_typed_reason_sends_an_empty_reason() {
    let (mut app, recorder) = connected();
    let key = pending_approval(&app);
    send(&mut app, ApprovalMsg::DenyOpen(key));
    drop(app.view());
    send(&mut app, ApprovalMsg::Deny(key));
    let reason = String::new();
    assert_eq!(
        respond(&recorder.take()),
        vec![(ApprovalDecision::Deny { reason }, None)]
    );
}

#[test]
fn deny_sends_the_trimmed_typed_reason() {
    let (mut app, recorder) = connected();
    let key = pending_approval(&app);
    send(&mut app, ApprovalMsg::DenyOpen(key));
    send(
        &mut app,
        ApprovalMsg::DenyReason(key, "  use a branch  ".into()),
    );
    send(&mut app, ApprovalMsg::Deny(key));
    let reason = "use a branch".to_owned();
    assert_eq!(
        respond(&recorder.take()),
        vec![(ApprovalDecision::Deny { reason }, None)]
    );
}

#[test]
fn deny_reason_is_cut_to_the_master_bound_at_a_char_boundary() {
    let (mut app, recorder) = connected();
    let key = pending_approval(&app);
    send(&mut app, ApprovalMsg::DenyOpen(key));
    send(
        &mut app,
        ApprovalMsg::DenyReason(key, "é".repeat(MAX_REASON)),
    );
    send(&mut app, ApprovalMsg::Deny(key));
    let sent = respond(&recorder.take());
    let [(ApprovalDecision::Deny { reason }, None)] = sent.as_slice() else {
        panic!("one deny expected");
    };
    assert_eq!(reason.len(), MAX_REASON);
    assert!(reason.chars().all(|c| c == 'é'));
}

#[test]
fn approve_and_remember_sends_the_suggested_path_rule() {
    let (mut app, recorder) = connected();
    let key = pending_approval(&app);
    send(&mut app, ApprovalMsg::Remember(key));
    drop(app.view());
    assert!(
        recorder.take().is_empty(),
        "opening the editor sends nothing"
    );
    send(&mut app, ApprovalMsg::ApproveRemembered(key));
    let rule = AllowRule {
        tool: "write".into(),
        effect: ToolEffect::WriteWorkspace,
        matcher: RuleMatcher::PathGlob("crates/binaries/gui/src/palette/mod.rs".into()),
    };
    assert_eq!(
        respond(&recorder.take()),
        vec![(ApprovalDecision::Approve, Some(rule))]
    );
}

#[test]
fn approve_and_remember_sends_the_edited_matcher() {
    let (mut app, recorder) = connected();
    let key = pending_approval(&app);
    send(&mut app, ApprovalMsg::Remember(key));
    send(&mut app, ApprovalMsg::MatcherText(key, "crates/**".into()));
    send(&mut app, ApprovalMsg::Matcher(key, MatcherKind::ArgvPrefix));
    send(&mut app, ApprovalMsg::ApproveRemembered(key));
    assert!(
        recorder.take().is_empty(),
        "a blank argv prefix sends nothing"
    );
    send(
        &mut app,
        ApprovalMsg::MatcherText(key, " cargo  fmt ".into()),
    );
    send(&mut app, ApprovalMsg::Matcher(key, MatcherKind::PathGlob));
    send(&mut app, ApprovalMsg::ApproveRemembered(key));
    let sent = respond(&recorder.take());
    let [(ApprovalDecision::Approve, Some(rule))] = sent.as_slice() else {
        panic!("one approve expected");
    };
    assert_eq!(rule.matcher, RuleMatcher::PathGlob("crates/**".into()));
}

#[test]
fn remembering_a_call_that_cannot_be_narrowed_asks_for_a_pattern_not_everything() {
    use client_state::view::{ContentView, TranscriptEntry};
    let (mut app, recorder) = connected();
    let key = pending_approval(&app);
    let mut model = (*app.model).clone();
    let view = Arc::make_mut(model.transcripts.get_mut(&key.0).unwrap());
    for turn in &mut view.turns {
        for entry in &mut Arc::make_mut(turn).entries {
            if let TranscriptEntry::Tool(call) = entry {
                call.args = ContentView::Inline(r#"{"path":"src/*.rs"}"#.into());
            }
        }
    }
    drop(app.update(Message::Snapshot(Arc::new(model))));
    send(&mut app, ApprovalMsg::Remember(key));
    send(&mut app, ApprovalMsg::ApproveRemembered(key));
    assert!(recorder.take().is_empty(), "the pattern is still blank");
    send(&mut app, ApprovalMsg::MatcherText(key, "src/**".into()));
    send(&mut app, ApprovalMsg::ApproveRemembered(key));
    let sent = respond(&recorder.take());
    let [(ApprovalDecision::Approve, Some(rule))] = sent.as_slice() else {
        panic!("one approve expected");
    };
    assert_eq!(rule.matcher, RuleMatcher::PathGlob("src/**".into()));
}

#[test]
fn approve_and_remember_with_any_arguments_sends_an_any_rule() {
    let (mut app, recorder) = connected();
    let key = pending_approval(&app);
    send(&mut app, ApprovalMsg::Remember(key));
    send(&mut app, ApprovalMsg::Matcher(key, MatcherKind::Any));
    send(&mut app, ApprovalMsg::ApproveRemembered(key));
    let sent = respond(&recorder.take());
    let [(ApprovalDecision::Approve, Some(rule))] = sent.as_slice() else {
        panic!("one approve expected");
    };
    assert_eq!(rule.matcher, RuleMatcher::Any);
}

#[test]
fn cancel_closes_the_editor_and_sends_nothing() {
    let (mut app, recorder) = connected();
    let key = pending_approval(&app);
    send(&mut app, ApprovalMsg::Remember(key));
    send(&mut app, ApprovalMsg::Cancel(key));
    assert!(app.layers.approval_draft(key).is_none());
    send(&mut app, ApprovalMsg::ApproveRemembered(key));
    assert!(recorder.take().is_empty());
}

#[test]
fn resolution_in_a_newer_snapshot_clears_answering_and_open_editors() {
    let (mut app, _recorder) = connected();
    let key = pending_approval(&app);
    send(&mut app, ApprovalMsg::Approve(key));
    send(&mut app, ApprovalMsg::DenyOpen(key));
    let model = resolved(&app, key, Actor::Master);
    drop(app.update(Message::Snapshot(model)));
    assert!(app.layers.approval_draft(key).is_none());
    drop(app.view());
}

#[test]
fn a_late_answer_shows_who_won_first() {
    let (mut app, _recorder) = connected();
    let key = pending_approval(&app);
    send(&mut app, ApprovalMsg::Approve(key));
    let other = Actor::Device(DeviceId::from_bytes([7; 32]));
    finish(
        &mut app,
        key,
        IntentStatus::Failed(IntentFailure::ApprovalResolved {
            state: ApprovalState::Denied,
            by: Some(other),
        }),
    );
    assert!(matches!(
        crate::approvals::answer(&app.model, key),
        Some(Answer::Late { .. })
    ));
    drop(app.update(Message::Snapshot(resolved(&app, key, other))));
    let text = resolved_text(
        &app.model,
        key.0,
        &card_of(&app, key),
        crate::approvals::answer(&app.model, key),
    )
    .unwrap();
    assert!(text.contains("by another device") && text.contains("answered elsewhere first"));
    assert!(!text.contains(&format!("{}", DeviceId::from_bytes([7; 32]))));
}

#[test]
fn a_winning_answer_is_attributed_to_this_device() {
    let (mut app, _recorder) = connected();
    let key = pending_approval(&app);
    send(&mut app, ApprovalMsg::Approve(key));
    finish(&mut app, key, IntentStatus::Completed(IntentReply::Done));
    assert_eq!(crate::approvals::answer(&app.model, key), Some(Answer::Won));
    let me = Actor::Device(DeviceId::from_bytes([1; 32]));
    drop(app.update(Message::Snapshot(resolved(&app, key, me))));
    let text = resolved_text(
        &app.model,
        key.0,
        &card_of(&app, key),
        crate::approvals::answer(&app.model, key),
    )
    .unwrap();
    assert_eq!(text, "Approved by this device");
}

#[test]
fn a_device_reads_by_name_never_by_its_fingerprint() {
    use crate::model::device_name;
    use client_state::view::{DeviceInfoView, DeviceKind};
    let (me, phone, stranger) = (
        DeviceId::from_bytes([1; 32]),
        DeviceId::from_bytes([2; 32]),
        DeviceId::from_bytes([3; 32]),
    );
    let row = |id, name: &str| DeviceInfoView {
        id,
        name: name.into(),
        kind: DeviceKind::Gui,
        paired_at: Timestamp::from_unix_millis(0).unwrap(),
        paired_via: None,
        last_seen: Timestamp::from_unix_millis(0).unwrap(),
        revoked_at: None,
        revoked_by: None,
        this_device: false,
    };
    let rows = [row(phone, "Phone")];
    assert_eq!(device_name(Some(me), &rows, me), "this device");
    assert_eq!(device_name(Some(me), &rows, phone), "Phone");
    assert_eq!(device_name(Some(me), &rows, stranger), "another device");
    assert_eq!(device_name(None, &[], stranger), "another device");
}

#[test]
fn a_failed_answer_keeps_the_card_answerable() {
    let (mut app, recorder) = connected();
    let key = pending_approval(&app);
    send(&mut app, ApprovalMsg::Approve(key));
    finish(
        &mut app,
        key,
        IntentStatus::Failed(IntentFailure::NotConnected),
    );
    assert!(crate::approvals::answer(&app.model, key).is_none());
    recorder.take();
    send(&mut app, ApprovalMsg::Approve(key));
    assert_eq!(
        respond(&recorder.take()).len(),
        1,
        "the card can answer again"
    );
}
