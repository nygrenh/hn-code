//! Stop, denial and steer against open scripts, and what success survives.
use crate::prelude::*;

use std::sync::Arc;

use agent::{Effect, re_exports::BoxFuture};
use serde_json::json;
use session::{
    ApprovalDecision, SessionEvent,
    re_exports::{ApprovalId, ApprovalOutcome, BlobRef, ItemId, MediaType, ToolStatus},
};
use tokio::{
    sync::{Notify, Semaphore},
    time::timeout,
};
use work_queue::{ItemState, StateKind, StopScope};

use super::super::{
    approval::approve,
    fixtures::{
        Act, DRAIN, Fault, Harness, Rule, Target, WAIT, config, device, enqueue, events,
        hanging_round, script_round, text_round, wait_calls, wait_events,
    },
    steer::steer,
    stop::stop,
};
use super::{calls, children, parents, requested, tool};
use crate::{RespondApprovalRequest, SessionBlobs, SessionHandle};

async fn three_pending(harness: &mut Harness) -> (SessionHandle, ItemId, Vec<ApprovalId>) {
    harness.with_tools(vec![tool("write", Effect::WriteWorkspace, Act::Reply)]);
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "write thrice").await;
    let pending = |events: &[SessionEvent]| -> Vec<ApprovalId> {
        events
            .iter()
            .filter_map(|event| match event {
                SessionEvent::ApprovalRequested(request) => Some(request.approval_id),
                _ => None,
            })
            .collect()
    };
    let events = wait_events(&handle, |events| pending(events).len() == 3).await;
    (handle, item, pending(&events))
}

fn outcomes(events: &[SessionEvent]) -> Vec<ApprovalOutcome> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::ApprovalResolved(resolved) => Some(resolved.resolution.outcome()),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_resolves_every_pending_approval_and_closes_children_before_the_parent() {
    let scripts = vec![script_round("three", json!(calls("write", 3)))];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let (handle, item, approvals) = three_pending(&mut harness).await;
    stop(&handle, StopScope::RunningTurn).await;
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state().kind(), StateKind::Stopped);
    let events = events(&handle).await;
    assert_eq!(outcomes(&events), [ApprovalOutcome::CancelledByStop; 3]);
    let ended = children(&events);
    assert_eq!(ended.len(), requested(&events).len());
    assert!(ended.iter().all(|end| end.status == ToolStatus::Cancelled));
    assert_eq!(parents(&events)[0].status, ToolStatus::Cancelled);
    let place = |found: fn(&SessionEvent) -> bool| events.iter().rposition(found).expect("event");
    let resolved = place(|event| matches!(event, SessionEvent::ApprovalResolved(_)));
    let closed = place(|event| matches!(event, SessionEvent::ToolCallCompleted(_)));
    let round = place(|event| matches!(event, SessionEvent::RoundAdmissionClosed(_)));
    let turn = place(|event| matches!(event, SessionEvent::TurnFinished(_)));
    assert!(resolved < closed && closed < round && round < turn);
    let late = handle
        .respond_approval(approve(approvals[0], device()))
        .await;
    assert!(late.is_err(), "a stopped approval stays stopped");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_denial_interrupts_sibling_approvals_and_the_turn_continues() {
    let scripts = vec![
        script_round("three", json!(calls("write", 3))),
        text_round("done"),
    ];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let (handle, item, approvals) = three_pending(&mut harness).await;
    let deny = RespondApprovalRequest {
        decision: ApprovalDecision::Deny { reason: None },
        ..approve(approvals[1], device())
    };
    handle.respond_approval(deny).await.expect("denied");
    harness
        .wait_item(item, |state| state == &ItemState::Succeeded)
        .await;
    let events = events(&handle).await;
    let mut resolved = outcomes(&events);
    resolved.sort_by_key(|outcome| *outcome != ApprovalOutcome::Denied);
    assert_eq!(
        resolved,
        [
            ApprovalOutcome::Denied,
            ApprovalOutcome::Interrupted,
            ApprovalOutcome::Interrupted
        ]
    );
    let statuses: Vec<_> = children(&events).iter().map(|end| end.status).collect();
    assert_eq!(
        statuses
            .iter()
            .filter(|s| **s == ToolStatus::Denied)
            .count(),
        1
    );
    assert_eq!(
        statuses
            .iter()
            .filter(|s| **s == ToolStatus::Cancelled)
            .count(),
        2
    );
    assert_eq!(parents(&events)[0].status, ToolStatus::Error);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_that_succeeds_with_a_steer_waiting_is_cancelled_without_its_store() {
    let gate = Arc::new(Semaphore::new(0));
    let scripts = vec![
        script_round("put", json!({"put": "one", "calls": calls("read", 1)})),
        script_round("load", json!({"absent": true})),
        text_round("done"),
    ];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let act = Act::Gate(Arc::clone(&gate));
    harness.with_tools(vec![tool("read", Effect::ReadWorkspace, act)]);
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "store").await;
    wait_events(&handle, |events| {
        events
            .iter()
            .filter(|event| matches!(event, SessionEvent::ToolCallStarted(_)))
            .count()
            == 2
    })
    .await;
    steer(&handle, "wait").await;
    gate.add_permits(1);
    harness
        .wait_item(item, |state| state == &ItemState::Succeeded)
        .await;
    let events = events(&handle).await;
    assert_eq!(children(&events)[0].status, ToolStatus::Ok);
    let parents = parents(&events);
    assert_eq!(parents[0].status, ToolStatus::Cancelled);
    assert!(parents[0].store_manifest.is_none());
    assert_eq!(parents[1].status, ToolStatus::Ok);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_after_an_accepted_success_keeps_its_store() {
    let scripts = vec![
        script_round("put", json!({"put": "one"})),
        hanging_round(&["half"]),
        script_round("load", json!({"load": "one"})),
        text_round("done"),
    ];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let stopped = enqueue(&handle, "store").await;
    wait_calls(&harness.provider, 2).await;
    stop(&handle, StopScope::RunningTurn).await;
    harness.wait_item(stopped, ItemState::is_terminal).await;
    let item = enqueue(&handle, "load").await;
    harness
        .wait_item(item, |state| state == &ItemState::Succeeded)
        .await;
    let events = events(&handle).await;
    let parents = parents(&events);
    assert_eq!(parents[0].status, ToolStatus::Ok);
    assert!(parents[0].store_manifest.is_some());
    assert_eq!(parents[1].status, ToolStatus::Ok);
}

/// Holds each blob write until released; a script's manifest is its only one here.
struct GatedBlobs {
    inner: Arc<dyn SessionBlobs>,
    reached: Notify,
    release: Notify,
}

impl std::fmt::Debug for GatedBlobs {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("GatedBlobs")
    }
}

impl SessionBlobs for GatedBlobs {
    fn put(&self, media_type: MediaType, bytes: Vec<u8>) -> BoxFuture<'_, Result<BlobRef, Error>> {
        Box::pin(async move {
            self.reached.notify_one();
            self.release.notified().await;
            self.inner.put(media_type, bytes).await
        })
    }
}

/// A success staged before the turn is cut off, but proposed after, is not accepted.
#[tokio::test(flavor = "multi_thread")]
async fn a_success_that_reaches_the_actor_after_a_stop_or_steer_is_cancelled() {
    for stopped in [true, false] {
        let scripts = vec![
            script_round("put", json!({"put": "one"})),
            text_round("done"),
        ];
        let mut harness = Harness::new(scripts, config(|_| {})).await;
        let blobs = Arc::new(GatedBlobs {
            inner: harness.blob_port(),
            reached: Notify::new(),
            release: Notify::new(),
        });
        harness.blobs = Some(Arc::clone(&blobs) as _);
        let (handle, _exit) = harness.start().await;
        let item = enqueue(&handle, "store").await;
        timeout(WAIT, blobs.reached.notified())
            .await
            .expect("manifest staged");
        if stopped {
            stop(&handle, StopScope::RunningTurn).await;
        } else {
            steer(&handle, "wait").await;
        }
        blobs.release.notify_one();
        let row = harness.wait_item(item, ItemState::is_terminal).await;
        let expected = if stopped {
            StateKind::Stopped
        } else {
            StateKind::Succeeded
        };
        assert_eq!(row.state().kind(), expected);
        let events = events(&handle).await;
        let parent = parents(&events)[0];
        assert_eq!(parent.status, ToolStatus::Cancelled, "stopped: {stopped}");
        assert!(parent.store_manifest.is_none());
        assert!(parent.output.is_some(), "the output is kept");
    }
}

/// The drain deadline bounds cleanup, not the store: a slow commit must not fail the turn.
#[tokio::test(flavor = "multi_thread")]
async fn a_parent_commit_slower_than_the_drain_does_not_fail_the_turn() {
    for denied in [false, true] {
        let first = script_round(
            "one",
            json!(calls(if denied { "write" } else { "read" }, 1)),
        );
        let mut harness = Harness::new(vec![first, text_round("done")], config(|_| {})).await;
        harness.with_tools(vec![
            tool("write", Effect::WriteWorkspace, Act::Reply),
            tool("read", Effect::ReadWorkspace, Act::Reply),
        ]);
        let release = Arc::new(Notify::new());
        let fault = Fault::HoldBefore(Arc::clone(&release));
        let hold = Rule::new(Target::ParentCompleted, fault);
        harness.store.arm(Arc::clone(&hold));
        let (handle, _exit) = harness.start().await;
        let item = enqueue(&handle, "go").await;
        if denied {
            let asked = |event: &SessionEvent| match event {
                SessionEvent::ApprovalRequested(request) => Some(request.approval_id),
                _ => None,
            };
            let seen = wait_events(&handle, |events| events.iter().any(|e| asked(e).is_some()));
            let approval = seen.await.iter().find_map(asked).expect("approval");
            let deny = RespondApprovalRequest {
                decision: ApprovalDecision::Deny { reason: None },
                ..approve(approval, device())
            };
            handle.respond_approval(deny).await.expect("denied");
        }
        timeout(WAIT, hold.hit.notified())
            .await
            .expect("committing");
        tokio::time::sleep(DRAIN * 2).await;
        release.notify_one();
        let row = harness.wait_item(item, ItemState::is_terminal).await;
        assert_eq!(row.state().kind(), StateKind::Succeeded, "denied: {denied}");
    }
}
