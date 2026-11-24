//! Auto-title across a crash: an interrupted title job is enqueued again at open, a
//! failed one is not.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::time::Duration;

use agent::{FinishReason, ModelEvent};
use session::{SessionEvent, TitleSource};
use tokio::time::{Instant, sleep, timeout};
use work_queue::{
    BackgroundPayload, InterruptReason, ItemPayload, ItemState, LaneKind, StateKind, WorkItem,
};

use super::{
    fixtures::{
        Harness, Step, WAIT, config, enqueue, exit_of, hanging_round, text_round, wait_calls,
        wait_events,
    },
    turn::timeout_shutdown,
};
use crate::SessionHandle;

async fn title_rows(handle: &SessionHandle) -> Vec<WorkItem> {
    timeout(WAIT, handle.list_queue(64))
        .await
        .expect("in time")
        .expect("list")
        .items
        .into_iter()
        .filter(|row| row.lane().kind() == LaneKind::Background)
        .collect()
}

/// Polls the title lane until `done` holds.
async fn wait_titles(handle: &SessionHandle, done: impl Fn(&[WorkItem]) -> bool) -> Vec<WorkItem> {
    let deadline = Instant::now() + WAIT;
    loop {
        let rows = title_rows(handle).await;
        if done(&rows) {
            return rows;
        }
        assert!(Instant::now() < deadline, "title lane stayed {rows:?}");
        sleep(Duration::from_millis(20)).await;
    }
}

fn from_turn(row: &WorkItem) -> Option<session::re_exports::TurnId> {
    match row.payload() {
        ItemPayload::Background(BackgroundPayload::GenerateTitle { from_turn }) => Some(*from_turn),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_title_job_cut_by_a_crash_is_enqueued_again_and_sets_the_title() {
    let mut harness = Harness::untitled(
        vec![text_round("reply")],
        vec![
            hanging_round(&["Half a"]),
            text_round("\"Fix the flaky test\"\n"),
        ],
        config(|_| {}),
    )
    .await;
    let (handle, _exit) = harness.start().await;
    let turn = enqueue(&handle, "the flaky test fails on CI").await;
    harness.wait_item(turn, ItemState::is_terminal).await;
    let running = wait_titles(&handle, |rows| {
        rows.iter().any(|row| row.state().is_executing())
    })
    .await;
    let source = running.first().and_then(from_turn).expect("title job");
    // The crash must cut the hanging round, not leave it to the requeued job.
    wait_calls(&harness.models.title, 1).await;
    harness.crash().await;

    let (handle, _exit) = harness.start().await;
    let rows = wait_titles(&handle, |rows| {
        rows.iter().any(|row| row.state() == &ItemState::Succeeded)
    })
    .await;
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows.iter().any(|row| matches!(
        row.state(),
        ItemState::Interrupted {
            reason: InterruptReason::Crash,
            ..
        }
    )));
    assert!(rows.iter().all(|row| from_turn(row) == Some(source)));
    let events = wait_events(&handle, |events| {
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::TitleSet(_)))
    })
    .await;
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::TitleSet(set) if set.source == TitleSource::Auto
    )));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_title_job_is_not_retried_on_reopen() {
    let empty = vec![Step::Event(ModelEvent::Finish {
        reason: FinishReason::EndTurn,
    })];
    let mut harness =
        Harness::untitled(vec![text_round("reply")], vec![empty], config(|_| {})).await;
    let (handle, exit) = harness.start().await;
    let turn = enqueue(&handle, "the flaky test fails on CI").await;
    harness.wait_item(turn, ItemState::is_terminal).await;
    wait_titles(&handle, |rows| {
        rows.iter()
            .any(|row| row.state().kind() == StateKind::Failed)
    })
    .await;
    timeout_shutdown(&handle).await;
    assert_eq!(exit_of(exit).await, Ok(()));

    let (handle, _exit) = harness.start().await;
    sleep(Duration::from_millis(200)).await;
    assert_eq!(title_rows(&handle).await.len(), 1);
    assert_eq!(harness.models.title.calls(), 1);
}
