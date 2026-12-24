//! Auto-title on the background lane: after the first turn, bounded, failure non-fatal.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{sync::Arc, time::Duration};

use agent::{FinishReason, ModelEvent};
use session::{SessionEvent, SessionStatus, TitleSource};
use tokio::time::timeout;
use work_queue::{FailureClass, ItemState, LaneKind, StateKind, StopScope, WorkItem};

use super::{
    fixtures::{
        Harness, SLOTS, Step, WAIT, config, device, enqueue, exit_of, hanging_round,
        idempotency_key, text_round, wait_events,
    },
    turn::timeout_shutdown,
};
use crate::{ModelPurpose, SessionHandle, StopRequest, WaitedForBy};

/// Waits until the title job runs and returns its item.
pub(super) async fn running_title_item(
    harness: &mut Harness,
) -> (SessionHandle, super::fixtures::Exit, WorkItem) {
    let (handle, exit) = harness.start().await;
    let turn = enqueue(&handle, "the flaky test fails on CI").await;
    harness.wait_item(turn, ItemState::is_terminal).await;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let listed = timeout(WAIT, handle.list_queue(0))
            .await
            .expect("in time")
            .expect("list");
        if let Some(row) = listed
            .items
            .into_iter()
            .find(|row| row.lane().kind() == LaneKind::Background && row.state().is_executing())
        {
            return (handle, exit, row);
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no running title job"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn title_items(harness: &Harness, handle: &SessionHandle) -> Vec<WorkItem> {
    let listed = timeout(WAIT, handle.list_queue(64))
        .await
        .expect("in time")
        .expect("list");
    let mut rows = Vec::new();
    for row in listed.items {
        if row.lane().kind() == LaneKind::Background {
            rows.push(harness.wait_item(row.id(), ItemState::is_terminal).await);
        }
    }
    rows
}

async fn first_turn_title_item(harness: &mut Harness) -> (SessionHandle, WorkItem) {
    let (handle, _exit) = harness.start().await;
    let turn = enqueue(&handle, "the flaky test fails on CI").await;
    harness.wait_item(turn, ItemState::is_terminal).await;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        if let [item] = &title_items(harness, &handle).await[..] {
            return (handle, item.clone());
        }
        assert!(tokio::time::Instant::now() < deadline, "no title item");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_title_runs_on_the_background_lane_after_the_first_turn_only() {
    let mut harness = Harness::untitled(
        vec![text_round("reply")],
        vec![text_round("\"Fix the flaky test\"\n")],
        config(|_| {}),
    )
    .await;
    let (handle, item) = first_turn_title_item(&mut harness).await;
    assert_eq!(item.state(), &ItemState::Succeeded);
    let events = wait_events(&handle, |events| {
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::TitleSet(_)))
    })
    .await;
    let set = events
        .iter()
        .find_map(|event| match event {
            SessionEvent::TitleSet(set) => Some(set.clone()),
            _ => None,
        })
        .expect("title set");
    assert_eq!(set.title.as_str(), "Fix the flaky test");
    assert_eq!(set.source, TitleSource::Auto);
    assert_eq!(set.item_id, Some(item.id()));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, SessionEvent::TurnStarted(started) if started.item_id == item.id())),
        "a title job writes no transcript turn"
    );
    let second = enqueue(&handle, "again").await;
    harness.wait_item(second, ItemState::is_terminal).await;
    assert_eq!(title_items(&harness, &handle).await.len(), 1);
    assert_eq!(harness.models.title.calls(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_title_job_fails_its_item_and_not_the_session() {
    let empty = vec![Step::Event(ModelEvent::Finish {
        reason: FinishReason::EndTurn,
    })];
    let mut harness =
        Harness::untitled(vec![text_round("reply")], vec![empty], config(|_| {})).await;
    let (handle, item) = first_turn_title_item(&mut harness).await;
    assert!(matches!(
        item.state(),
        ItemState::Failed {
            class: FailureClass::ProviderInvalidResponse,
            ..
        }
    ));
    assert_eq!(handle.status().current().status, SessionStatus::Idle);
    let next = enqueue(&handle, "still works").await;
    assert_eq!(
        harness
            .wait_item(next, ItemState::is_terminal)
            .await
            .state(),
        &ItemState::Succeeded
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hanging_title_job_is_bounded_by_the_title_deadline() {
    let mut harness = Harness::untitled(
        vec![text_round("reply")],
        vec![hanging_round(&["Half a"])],
        config(|parts| parts.title_deadline = Duration::from_millis(200)),
    )
    .await;
    let (_handle, item) = first_turn_title_item(&mut harness).await;
    assert!(matches!(
        item.state(),
        ItemState::Failed {
            class: FailureClass::ProviderTimeout,
            ..
        }
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_of_a_running_title_job_records_it_stopped() {
    let mut harness = Harness::untitled(
        vec![text_round("reply")],
        vec![hanging_round(&["Half a"])],
        config(|_| {}),
    )
    .await;
    let (handle, _exit, item) = running_title_item(&mut harness).await;
    let accepted = timeout(
        WAIT,
        handle.stop(StopRequest {
            scope: StopScope::Item(item.id()),
            by: device(),
            key: idempotency_key(),
        }),
    )
    .await
    .expect("in time")
    .expect("stop");
    assert!(
        accepted
            .targets
            .iter()
            .all(|target| target.state == StateKind::Stopping)
    );
    let row = harness.wait_item(item.id(), ItemState::is_terminal).await;
    assert_eq!(row.state().kind(), StateKind::Stopped);
    assert!(harness.resources.all_released());
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_interrupts_a_running_title_job_and_closes_cleanly() {
    let mut harness = Harness::untitled(
        vec![text_round("reply")],
        vec![hanging_round(&["Half a"])],
        config(|_| {}),
    )
    .await;
    let (handle, exit, item) = running_title_item(&mut harness).await;
    timeout_shutdown(&handle).await;
    assert_eq!(exit_of(exit).await, Ok(()));
    let row = harness.item(item.id()).await;
    assert_eq!(row.state().kind(), StateKind::Interrupted);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_title_waits_for_its_model_past_its_own_deadline() {
    let deadline = Duration::from_secs(1);
    let mut harness = Harness::untitled(
        vec![text_round("reply")],
        vec![text_round("A title")],
        config(|parts| parts.title_deadline = deadline),
    )
    .await;
    let model = Arc::clone(&harness.resources.title_model);
    let slots = u32::try_from(SLOTS).expect("small");
    let busy = model.acquire_many(slots).await.expect("slots");
    let (_handle, _exit, item) = running_title_item(&mut harness).await;
    tokio::time::sleep(deadline + deadline / 2).await;
    drop(busy);
    let row = harness.wait_item(item.id(), ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
    let requests = harness.resources.model_requests.lock().expect("lock");
    let title = requests.last().expect("a request");
    assert_eq!(title.purpose, ModelPurpose::Title);
    assert_eq!(title.waited_for_by, WaitedForBy::Nobody);
}
