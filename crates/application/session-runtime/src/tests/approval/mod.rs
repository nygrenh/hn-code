//! Durable approvals: first writer wins, Stop, restart, timeout, remember, replay.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use agent::{Effect, EffectSet};
use session::{
    ApprovalDecision, SessionEvent, ToolDecision,
    re_exports::{
        Actor, AllowMatcher, AllowRuleSpec, AllowRuleTool, ApprovalId, ApprovalOutcome,
        ApprovalTimeout, DeviceId, ToolStatus,
    },
};
use tokio::time::timeout;
use work_queue::{
    Delivery, Effect as RuleEffect, EnqueueCommand, ItemPayload, ItemState, Lane, ProfileChoice,
    SetPolicy, StateKind, StopScope, TimeoutChoice, TurnOverrides, TurnPayload,
};

use super::fixtures::{
    Act, FakeTool, Harness, WAIT, config, device, enqueue, events, idempotency_key, text_round,
    tool_round, wait_events,
};
use crate::{
    EnqueueRequest, ErrorKind, RespondApprovalRequest, SessionHandle, StopRequest, actor::Faults,
};

fn other_device() -> Actor {
    Actor::Device(DeviceId::from_bytes([8; 32]))
}

/// A harness whose model calls one write tool, which needs approval in agent mode.
async fn writing(scripts_after: Vec<Vec<super::fixtures::Step>>) -> Harness {
    let mut scripts = vec![tool_round("c1", "write", "{\"path\":\"a\"}")];
    scripts.extend(scripts_after);
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let tool = FakeTool::new("write", EffectSet::from(Effect::WriteWorkspace), Act::Reply);
    harness.with_tools(vec![Arc::new(tool)]);
    harness
}

pub(super) async fn pending_approval(handle: &SessionHandle) -> ApprovalId {
    let events = wait_events(handle, |events| {
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::ApprovalRequested(_)))
    })
    .await;
    events
        .iter()
        .find_map(|event| match event {
            SessionEvent::ApprovalRequested(requested) => Some(requested.approval_id),
            _ => None,
        })
        .expect("requested")
}

pub(super) fn approve(approval: ApprovalId, by: Actor) -> RespondApprovalRequest {
    RespondApprovalRequest {
        approval,
        decision: ApprovalDecision::Approve { remember: None },
        by,
        key: idempotency_key(),
    }
}

fn resolutions(events: &[SessionEvent]) -> Vec<ApprovalOutcome> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::ApprovalResolved(resolved) => Some(resolved.resolution.outcome()),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn two_responders_first_writer_wins_and_the_late_one_sees_the_outcome() {
    let mut harness = writing(vec![text_round("done")]).await;
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "edit").await;
    let approval = pending_approval(&handle).await;
    assert_eq!(
        handle.status().current().status,
        session::SessionStatus::AwaitingApproval
    );
    // A turn that waits for a person holds no place at the model server.
    timeout(WAIT, async {
        while harness.resources.given_up.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the place is given up");
    let first = timeout(WAIT, handle.respond_approval(approve(approval, device())))
        .await
        .expect("in time")
        .expect("first answer");
    assert_eq!(first.outcome, ApprovalOutcome::Approved);
    assert!(!first.replayed);
    let late = timeout(
        WAIT,
        handle.respond_approval(RespondApprovalRequest {
            decision: ApprovalDecision::Deny { reason: None },
            ..approve(approval, other_device())
        }),
    )
    .await
    .expect("in time")
    .expect_err("late answer");
    assert_eq!(
        late.kind(),
        ErrorKind::ApprovalResolved {
            outcome: ApprovalOutcome::Approved,
            by: Some(device())
        }
    );
    harness
        .wait_item(item, |state| state == &ItemState::Succeeded)
        .await;
    let events = events(&handle).await;
    assert_eq!(resolutions(&events), vec![ApprovalOutcome::Approved]);
    let completed = events.iter().find_map(|event| match event {
        SessionEvent::ToolCallCompleted(completed) => Some(completed.status),
        _ => None,
    });
    assert_eq!(completed, Some(ToolStatus::Ok));
    let notice = handle.index_updates().current().last_approval;
    assert!(matches!(
        notice,
        Some(crate::ApprovalNotice::Resolved { outcome: ApprovalOutcome::Approved, by, .. })
            if by == device()
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn replayed_answer_with_the_same_key_returns_the_stored_resolution() {
    let mut harness = writing(vec![text_round("done")]).await;
    let (handle, _exit) = harness.start().await;
    let _item = enqueue(&handle, "edit").await;
    let approval = pending_approval(&handle).await;
    let request = approve(approval, device());
    let first = handle
        .respond_approval(request.clone())
        .await
        .expect("answer");
    let again = handle.respond_approval(request).await.expect("replay");
    assert!(again.replayed);
    assert_eq!(again.resolved_seq, first.resolved_seq);
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_while_pending_resolves_cancelled_by_stop_and_a_late_answer_fails() {
    let mut harness = writing(vec![text_round("never")]).await;
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "edit").await;
    let approval = pending_approval(&handle).await;
    let stop = StopRequest {
        scope: StopScope::RunningTurn,
        by: device(),
        key: idempotency_key(),
    };
    handle.stop(stop).await.expect("stop");
    harness
        .wait_item(item, |state| state.kind() == StateKind::Stopped)
        .await;
    let late = handle
        .respond_approval(approve(approval, other_device()))
        .await
        .expect_err("late answer");
    assert_eq!(
        late.kind(),
        ErrorKind::ApprovalResolved {
            outcome: ApprovalOutcome::CancelledByStop,
            by: Some(device())
        }
    );
    assert_eq!(
        resolutions(&events(&handle).await),
        vec![ApprovalOutcome::CancelledByStop]
    );
    assert!(harness.resources.all_released());
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_while_pending_resolves_interrupted_and_reconnect_replays_both_events() {
    let mut harness = writing(vec![text_round("never")]).await;
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "edit").await;
    let approval = pending_approval(&handle).await;
    harness.crash().await;
    let (handle, _exit) = harness.start().await;
    let row = harness.item(item).await;
    assert_eq!(row.state().kind(), StateKind::Interrupted);
    // A reconnecting subscriber replays the request and its resolution from the log.
    let replayed = events(&handle).await;
    assert!(
        replayed
            .iter()
            .any(|event| matches!(event, SessionEvent::ApprovalRequested(_)))
    );
    assert_eq!(resolutions(&replayed), vec![ApprovalOutcome::Interrupted]);
    let late = handle
        .respond_approval(approve(approval, device()))
        .await
        .expect_err("late answer");
    assert!(matches!(
        late.kind(),
        ErrorKind::ApprovalResolved {
            outcome: ApprovalOutcome::Interrupted,
            ..
        }
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shutdown_while_pending_resolves_interrupted_not_stopped() {
    let mut harness = writing(vec![text_round("never")]).await;
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "edit").await;
    let _approval = pending_approval(&handle).await;
    super::turn::timeout_shutdown(&handle).await;
    let (handle, _exit) = harness.start().await;
    let row = harness.item(item).await;
    assert_eq!(row.state().kind(), StateKind::Interrupted);
    let outcomes = resolutions(&events(&handle).await);
    assert_eq!(outcomes, vec![ApprovalOutcome::Interrupted]);
}

#[tokio::test(flavor = "multi_thread")]
async fn session_approval_timeout_denies_the_call_and_the_turn_continues() {
    let mut harness = writing(vec![text_round("after")]).await;
    let faults = Faults {
        approval_timeout: Some(Duration::from_millis(200)),
        ..Faults::default()
    };
    let (handle, _exit) = harness.start_with(faults).await;
    let policy = SetPolicy::new(
        None,
        ProfileChoice::Keep,
        TimeoutChoice::Set(ApprovalTimeout::from_millis(30_000).expect("timeout")),
        Vec::new(),
    )
    .expect("policy");
    let command = EnqueueCommand::new(
        Lane::Turn,
        ItemPayload::Turn(TurnPayload::SetPolicy(policy)),
        TurnOverrides::default(),
        Delivery::NextTurn,
    )
    .expect("command");
    handle
        .enqueue(EnqueueRequest {
            command,
            by: device(),
            key: idempotency_key(),
            uploads: Vec::new(),
        })
        .await
        .expect("policy enqueued");
    let item = enqueue(&handle, "edit").await;
    harness
        .wait_item(item, |state| state == &ItemState::Succeeded)
        .await;
    let events = events(&handle).await;
    assert_eq!(resolutions(&events), vec![ApprovalOutcome::TimedOut]);
    let requested = events.iter().find_map(|event| match event {
        SessionEvent::ApprovalRequested(requested) => Some(requested.timeout_at),
        _ => None,
    });
    assert!(matches!(requested, Some(Some(_))), "timeout_at is stored");
    let status = events.iter().find_map(|event| match event {
        SessionEvent::ToolCallCompleted(completed) => Some(completed.status),
        _ => None,
    });
    assert_eq!(status, Some(ToolStatus::ApprovalTimedOut));
}

#[tokio::test(flavor = "multi_thread")]
async fn remembered_rule_is_added_and_allows_the_next_call() {
    let mut harness = writing(vec![
        tool_round("c2", "write", "{\"path\":\"b\"}"),
        text_round("done"),
    ])
    .await;
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "edit twice").await;
    let approval = pending_approval(&handle).await;
    let remember = AllowRuleSpec {
        tool: AllowRuleTool::new("write").expect("tool"),
        effect: RuleEffect::WriteWorkspace,
        matcher: AllowMatcher::Any,
        environment: None,
    };
    let answered = handle
        .respond_approval(RespondApprovalRequest {
            decision: ApprovalDecision::Approve {
                remember: Some(remember),
            },
            ..approve(approval, device())
        })
        .await
        .expect("answer");
    assert_eq!(answered.outcome, ApprovalOutcome::Approved);
    harness
        .wait_item(item, |state| state == &ItemState::Succeeded)
        .await;
    let events = events(&handle).await;
    assert!(
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::AllowRuleAdded(_)))
    );
    let decisions: Vec<ToolDecision> = events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::ToolCallRequested(requested) if requested.origin.parent().is_some() => {
                Some(requested.decision)
            }
            _ => None,
        })
        .collect();
    assert!(matches!(
        decisions[..],
        [ToolDecision::NeedsApproval, ToolDecision::RuleAllowed(_)]
    ));
    assert!(matches!(
        resolutions(&events)[..],
        [ApprovalOutcome::Approved]
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn answer_to_an_unknown_approval_is_not_found() {
    let mut harness = writing(Vec::new()).await;
    let (handle, _exit) = harness.start().await;
    let error = handle
        .respond_approval(approve(ApprovalId::from_bytes([9; 16]), device()))
        .await
        .expect_err("unknown");
    assert_eq!(
        error.kind(),
        ErrorKind::NotFound {
            entity: crate::RuntimeEntity::Approval
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn resolving_one_of_two_approvals_preserves_the_oldest_pending_notice() {
    let scripts = vec![
        super::fixtures::script_round(
            "two",
            serde_json::json!([["write", "{\"path\":\"a\"}"], ["write", "{\"path\":\"b\"}"]]),
        ),
        text_round("done"),
    ];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    harness.with_tools(vec![Arc::new(FakeTool::new(
        "write",
        EffectSet::from(Effect::WriteWorkspace),
        Act::Reply,
    ))]);
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "write twice").await;
    let events = wait_events(&handle, |events| {
        events
            .iter()
            .filter(|event| matches!(event, SessionEvent::ApprovalRequested(_)))
            .count()
            == 2
    })
    .await;
    let requests: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::ApprovalRequested(request) => Some(request.approval_id),
            _ => None,
        })
        .collect();
    let index = handle.index_updates();
    assert_eq!(index.current().summary.pending_approval_count, 2);
    handle
        .respond_approval(approve(requests[1], device()))
        .await
        .expect("second approval");
    let current = index.current();
    assert_eq!(current.summary.pending_approval_count, 1);
    assert!(
        matches!(current.oldest_pending, Some(crate::ApprovalNotice::Requested { approval_id, .. }) if approval_id == requests[0])
    );
    handle
        .stop(StopRequest {
            scope: StopScope::Item(item),
            by: device(),
            key: idempotency_key(),
        })
        .await
        .expect("stop");
    harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(index.current().summary.pending_approval_count, 0);
    assert!(index.current().oldest_pending.is_none());
}
