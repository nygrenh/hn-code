//! Retry through the actor: allowed states, links, and no re-run of effects.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::{Arc, atomic::Ordering};

use agent::{Effect, EffectSet};
use session::{
    SessionEvent, TurnLineage,
    re_exports::{ItemId, TurnId},
};
use tokio::time::timeout;
use work_queue::{ItemState, RetryCommand, StateKind};

use super::{
    edits::{blocked, stop_running},
    fixtures::{
        Act, FakeTool, Harness, WAIT, config, device, enqueue, events, hanging_round,
        idempotency_key, next, subscribe, text_round, tool_round, wait_events,
    },
};
use crate::{DeltaMode, Enqueued, ErrorKind, RetryRequest, SessionHandle, SubscriptionItem};

pub(super) async fn try_retry(handle: &SessionHandle, item: ItemId) -> Result<Enqueued, Error> {
    timeout(
        WAIT,
        handle.retry(RetryRequest {
            command: RetryCommand {
                item,
                overrides: None,
            },
            by: device(),
            key: idempotency_key(),
        }),
    )
    .await
    .expect("retry in time")
}

fn started(events: &[SessionEvent], item: ItemId) -> session::TurnStarted {
    events
        .iter()
        .find_map(|event| match event {
            SessionEvent::TurnStarted(started) if started.item_id == item => {
                Some((**started).clone())
            }
            _ => None,
        })
        .expect("started")
}

fn not_retryable(error: &Error) -> Option<StateKind> {
    match error.kind() {
        ErrorKind::Queue {
            kind: work_queue::ErrorKind::NotRetryable { state, .. },
        } => Some(state),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_is_refused_unless_the_item_failed_was_interrupted_or_stopped() {
    let scripts = vec![text_round("done"), hanging_round(&["held"])];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let done = enqueue(&handle, "done").await;
    harness.wait_item(done, ItemState::is_terminal).await;
    let error = try_retry(&handle, done).await.expect_err("succeeded");
    assert_eq!(not_retryable(&error), Some(StateKind::Succeeded));
    let running = enqueue(&handle, "hold").await;
    harness
        .wait_item(running, |state| state == &ItemState::Running)
        .await;
    let queued = enqueue(&handle, "queued").await;
    let error = try_retry(&handle, queued).await.expect_err("queued");
    assert_eq!(not_retryable(&error), Some(StateKind::Queued));
    let error = try_retry(&handle, ItemId::from_bytes([9; 16]))
        .await
        .expect_err("unknown");
    assert!(matches!(error.kind(), ErrorKind::NotFound { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_of_a_stopped_turn_links_the_original_and_supersedes_its_turn() {
    let scripts = vec![hanging_round(&["held"]), text_round("again")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let (handle, original, _) = blocked(&mut harness, []).await;
    stop_running(&handle).await;
    harness.wait_item(original, ItemState::is_terminal).await;
    let retried = try_retry(&handle, original).await.expect("retry");
    assert_eq!(retried.item.retry_of(), Some(original));
    let row = harness
        .wait_item(retried.item.id(), ItemState::is_terminal)
        .await;
    assert_eq!(row.state(), &ItemState::Succeeded);
    let events = events(&handle).await;
    let old = started(&events, original);
    let new = started(&events, retried.item.id());
    assert_eq!(new.parent_turn_id, old.parent_turn_id);
    assert_eq!(
        new.lineage,
        TurnLineage::Retry {
            supersedes: old.turn_id,
            retry_of_item: original,
        }
    );
    assert_eq!(
        harness.item(original).await.state().kind(),
        StateKind::Stopped,
        "the original is never changed"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_of_an_interrupted_turn_never_reruns_its_effects() {
    let scripts = vec![tool_round("c1", "write", "{}"), text_round("fresh answer")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let tool = Arc::new(FakeTool::new(
        "write",
        EffectSet::from(Effect::ReadWorkspace),
        Act::SpoolAndHang(b"partial".to_vec()),
    ));
    harness.with_tools(vec![Arc::clone(&tool) as Arc<dyn agent::Tool>]);
    let (handle, _exit) = harness.start().await;
    let original = enqueue(&handle, "write it").await;
    let mut live = subscribe(&handle, 0, None, DeltaMode::On).await;
    while !matches!(next(&mut live).await, SubscriptionItem::ToolOutput(_)) {}
    harness.crash().await;
    let (handle, _exit) = harness.start().await;
    let calls = harness.provider.calls();
    assert_eq!(
        harness.item(original).await.state().kind(),
        StateKind::Interrupted
    );
    assert_eq!(harness.provider.calls(), calls, "recovery re-runs nothing");
    let retried = try_retry(&handle, original).await.expect("retry");
    harness
        .wait_item(retried.item.id(), ItemState::is_terminal)
        .await;
    assert_eq!(
        tool.invoked.load(Ordering::SeqCst),
        1,
        "the effect ran once"
    );
    let events = events(&handle).await;
    let starts = events
        .iter()
        .filter(|event| matches!(event, SessionEvent::ToolCallStarted(started) if started.deadline_class == event_records::ToolDeadline::Native))
        .count();
    assert_eq!(starts, 1);
    assert!(matches!(
        started(&events, retried.item.id()).lineage,
        TurnLineage::Retry { retry_of_item, .. } if retry_of_item == original
    ));
}
