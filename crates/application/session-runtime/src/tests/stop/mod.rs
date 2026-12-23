//! Stop of running and queued items, idempotency, and the drain-timeout abort.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use session::{
    SessionEvent, TurnEnd,
    re_exports::{Content, StopResult},
};
use tokio::time::timeout;
use work_queue::{ItemState, StateKind, StopScope};

use super::{
    fixtures::{
        Harness, WAIT, config, device, enqueue, events, exit_of, finished, hanging_round,
        idempotency_key, subscribe, wait_delta_text, wait_events,
    },
    turn::timeout_shutdown,
};
use crate::{DeltaMode, SessionHandle, StopAccepted, StopRequest, StopTargetState, actor::Faults};

pub(super) async fn stop(handle: &SessionHandle, scope: StopScope) -> StopAccepted {
    stop_with(handle, scope, idempotency_key()).await
}

async fn stop_with(
    handle: &SessionHandle,
    scope: StopScope,
    key: session::re_exports::IdempotencyKey,
) -> StopAccepted {
    let request = StopRequest {
        scope,
        by: device(),
        key,
    };
    timeout(WAIT, handle.stop(request))
        .await
        .expect("stop in time")
        .expect("stop accepted")
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_mid_stream_keeps_the_partial_block_and_releases_resources() {
    let mut harness =
        Harness::new(vec![hanging_round(&["partial ", "text"])], config(|_| {})).await;
    let (handle, exit) = harness.start().await;
    let mut live = subscribe(&handle, 0, None, DeltaMode::On).await;
    let item = enqueue(&handle, "go").await;
    wait_delta_text(&mut live, "partial text").await;
    let accepted = stop(&handle, StopScope::RunningTurn).await;
    assert_eq!(
        accepted.targets,
        vec![StopTargetState {
            item,
            state: StateKind::Stopping
        }]
    );
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state().kind(), StateKind::Stopped);
    let events = events(&handle).await;
    let partial = events.iter().find_map(|event| match event {
        SessionEvent::BlockCompleted(block) if block.partial => Some(block.content.clone()),
        _ => None,
    });
    assert!(matches!(partial, Some(Content::Inline(text)) if text.as_str() == "partial text"));
    assert!(matches!(
        finished(&events)[..],
        [finished] if matches!(finished.end, TurnEnd::Stopped { .. }) && !finished.cleanup_incomplete
    ));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::StopApplied(applied) if applied.result == StopResult::Stopped
    )));
    assert!(harness.resources.all_released());
    timeout_shutdown(&handle).await;
    assert_eq!(exit_of(exit).await, Ok(()));
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_of_a_queued_item_cancels_it_and_replays_idempotently() {
    let mut harness = Harness::new(vec![hanging_round(&["busy"])], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let running = enqueue(&handle, "first").await;
    harness
        .wait_item(running, |state| state == &ItemState::Running)
        .await;
    let queued = enqueue(&handle, "second").await;
    let key = idempotency_key();
    let accepted = stop_with(&handle, StopScope::Item(queued), key).await;
    assert_eq!(
        accepted.targets,
        vec![StopTargetState {
            item: queued,
            state: StateKind::Cancelled
        }]
    );
    assert_eq!(
        harness.item(queued).await.state().kind(),
        StateKind::Cancelled
    );
    let replay = stop_with(&handle, StopScope::Item(queued), key).await;
    assert!(replay.replayed);
    assert_eq!(replay.stop_item, accepted.stop_item);
    let again = stop(&handle, StopScope::Item(queued)).await;
    assert_eq!(
        again.targets.first().map(|target| target.state),
        Some(StateKind::Cancelled),
        "terminal target is a no-op"
    );
    assert_eq!(harness.item(running).await.state(), &ItemState::Running);
    stop(&handle, StopScope::RunningTurn).await;
    harness.wait_item(running, ItemState::is_terminal).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_with_no_running_turn_succeeds_with_no_targets() {
    let mut harness = Harness::new(vec![hanging_round(&[])], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let accepted = stop(&handle, StopScope::RunningTurn).await;
    assert!(accepted.targets.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn drain_timeout_aborts_the_child_and_records_incomplete_cleanup() {
    let mut harness = Harness::new(vec![hanging_round(&["stuck"])], config(|_| {})).await;
    let faults = Faults {
        hang_after_turn: true,
        ..Faults::default()
    };
    let (handle, exit) = harness.start_with(faults).await;
    let item = enqueue(&handle, "go").await;
    harness
        .wait_item(item, |state| state == &ItemState::Running)
        .await;
    stop(&handle, StopScope::RunningTurn).await;
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state().kind(), StateKind::Stopped);
    let events = wait_events(&handle, |events| !finished(events).is_empty()).await;
    assert!(
        finished(&events)
            .first()
            .is_some_and(|end| end.cleanup_incomplete)
    );
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::StopApplied(applied)
            if applied.result == StopResult::DrainTimeout && applied.cleanup_incomplete
    )));
    assert!(harness.resources.all_released());
    timeout_shutdown(&handle).await;
    assert_eq!(exit_of(exit).await, Ok(()));
}
