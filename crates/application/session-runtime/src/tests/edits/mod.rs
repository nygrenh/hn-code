//! Queue edits through the actor: per-item revisions, lanes, order, overrides, replays.
use crate::prelude::*;

use session::{
    SessionEvent,
    re_exports::{IdempotencyKey, ItemId, Mode, ProfileId},
};
use tokio::time::timeout;
use work_queue::{
    EditCommand, ItemRevision, ItemState, MoveTo, StateKind, StopScope, TurnOverrides,
};

use super::{
    fixtures::{
        Harness, Run, WAIT, config, device, enqueue, events, hanging_round, idempotency_key,
        text_round, wait_calls, wait_events,
    },
    workspace::{execute, submit},
};
use crate::{EditRequest, Edited, ErrorKind, SessionHandle, StopRequest};

pub(super) async fn try_edit(
    handle: &SessionHandle,
    command: EditCommand,
    key: IdempotencyKey,
) -> Result<Edited, Error> {
    timeout(
        WAIT,
        handle.edit(EditRequest {
            command,
            by: device(),
            key,
            uploads: Vec::new(),
        }),
    )
    .await
    .expect("edit in time")
}

pub(super) async fn edit(handle: &SessionHandle, command: EditCommand) -> Edited {
    try_edit(handle, command, idempotency_key())
        .await
        .expect("edit")
}

pub(super) async fn stop_running(handle: &SessionHandle) {
    timeout(
        WAIT,
        handle.stop(StopRequest {
            scope: StopScope::RunningTurn,
            by: device(),
            key: idempotency_key(),
        }),
    )
    .await
    .expect("stop in time")
    .expect("stop");
}

/// A hanging turn holds the lane; `queued` turns wait behind it.
///
/// Returns once the hanging script is consumed, so a stop cannot leave it to a later turn.
pub(super) async fn blocked<const N: usize>(
    harness: &mut Harness,
    queued: [&str; N],
) -> (SessionHandle, ItemId, [ItemId; N]) {
    let (handle, _exit) = harness.start().await;
    let calls = harness.provider.calls();
    let running = enqueue(&handle, "hold the lane").await;
    harness
        .wait_item(running, |state| state == &ItemState::Running)
        .await;
    wait_calls(&harness.provider, calls + 1).await;
    let mut items = [ItemId::from_bytes([0; 16]); N];
    for (slot, body) in items.iter_mut().zip(queued) {
        *slot = enqueue(&handle, body).await;
    }
    (handle, running, items)
}

pub(super) fn started_items(events: &[SessionEvent]) -> Vec<ItemId> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::TurnStarted(started) => Some(started.item_id),
            _ => None,
        })
        .collect()
}

fn queue_kind(error: &Error) -> work_queue::ErrorKind {
    match error.kind() {
        ErrorKind::Queue { kind } => kind,
        other => panic!("not a queue error: {other:?}"),
    }
}

fn scripts() -> Vec<Vec<super::fixtures::Step>> {
    vec![hanging_round(&["held"]), text_round("reply")]
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_item_revision_is_rejected_and_the_row_is_unchanged() {
    let mut harness = Harness::new(scripts(), config(|_| {})).await;
    let (handle, _running, items) = blocked(&mut harness, ["a", "b"]).await;
    let moved = edit(
        &handle,
        EditCommand::Move {
            item: items[0],
            expected: ItemRevision::INITIAL,
            to: MoveTo::Tail,
        },
    )
    .await;
    assert!(moved.queue_change_seq > 0);
    let error = try_edit(
        &handle,
        EditCommand::Move {
            item: items[0],
            expected: ItemRevision::INITIAL,
            to: MoveTo::Head,
        },
        idempotency_key(),
    )
    .await
    .expect_err("stale");
    assert!(matches!(
        queue_kind(&error),
        work_queue::ErrorKind::StaleRevision { current, .. } if current == moved.item.revision()
    ));
    assert_eq!(harness.item(items[0]).await, moved.item, "row unchanged");
}

#[tokio::test(flavor = "multi_thread")]
async fn move_anchored_on_another_lanes_item_is_rejected() {
    let mut harness = Harness::new(scripts(), config(|_| {})).await;
    *harness.executor.run.lock().expect("lock") = Run::Hang(Vec::new());
    let (handle, _running, items) = blocked(&mut harness, ["a"]).await;
    let job = submit(&handle, execute()).await;
    let error = try_edit(
        &handle,
        EditCommand::Move {
            item: items[0],
            expected: ItemRevision::INITIAL,
            to: MoveTo::After(job),
        },
        idempotency_key(),
    )
    .await
    .expect_err("anchor in another lane");
    assert!(matches!(
        queue_kind(&error),
        work_queue::ErrorKind::AnchorNotInLane { anchor } if anchor == job
    ));
    assert_eq!(
        harness.item(items[0]).await.revision(),
        ItemRevision::INITIAL
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn moved_turns_run_in_their_new_order() {
    let mut harness = Harness::new(scripts(), config(|_| {})).await;
    let (handle, running, items) = blocked(&mut harness, ["a", "b", "c"]).await;
    let (a, b, c) = (items[0], items[1], items[2]);
    edit(
        &handle,
        EditCommand::Move {
            item: c,
            expected: ItemRevision::INITIAL,
            to: MoveTo::Head,
        },
    )
    .await;
    edit(
        &handle,
        EditCommand::Move {
            item: a,
            expected: ItemRevision::INITIAL,
            to: MoveTo::After(b),
        },
    )
    .await;
    stop_running(&handle).await;
    let events = wait_events(&handle, |events| started_items(events).len() == 4).await;
    assert_eq!(started_items(&events), vec![running, c, b, a]);
}

#[tokio::test(flavor = "multi_thread")]
async fn edit_of_a_finished_item_reports_its_state() {
    let mut harness = Harness::new(scripts(), config(|_| {})).await;
    let (handle, running, _items) = blocked(&mut harness, []).await;
    stop_running(&handle).await;
    harness.wait_item(running, ItemState::is_terminal).await;
    let error = try_edit(
        &handle,
        EditCommand::Cancel {
            item: running,
            expected: None,
        },
        idempotency_key(),
    )
    .await
    .expect_err("not queued");
    assert!(matches!(
        queue_kind(&error),
        work_queue::ErrorKind::NotQueued {
            state: StateKind::Stopped,
            ..
        }
    ));
    let unknown = try_edit(
        &handle,
        EditCommand::Cancel {
            item: ItemId::from_bytes([9; 16]),
            expected: None,
        },
        idempotency_key(),
    )
    .await
    .expect_err("unknown");
    assert!(matches!(unknown.kind(), ErrorKind::NotFound { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_replays_with_the_same_key_and_conflicts_with_another_command() {
    let mut harness = Harness::new(scripts(), config(|_| {})).await;
    let (handle, _running, items) = blocked(&mut harness, ["a", "b"]).await;
    let key = idempotency_key();
    let cancel = EditCommand::Cancel {
        item: items[0],
        expected: Some(ItemRevision::INITIAL),
    };
    let first = try_edit(&handle, cancel.clone(), key)
        .await
        .expect("cancel");
    assert_eq!(first.item.state().kind(), StateKind::Cancelled);
    let replay = try_edit(&handle, cancel, key).await.expect("replay");
    assert!(replay.replayed);
    assert_eq!(replay.item, first.item);
    let other = EditCommand::Cancel {
        item: items[1],
        expected: None,
    };
    let conflict = try_edit(&handle, other, key).await.expect_err("conflict");
    assert_eq!(conflict.kind(), ErrorKind::IdempotencyConflict);
    assert_eq!(harness.item(items[1]).await.state(), &ItemState::Queued);
}

#[tokio::test(flavor = "multi_thread")]
async fn per_turn_overrides_are_resolved_at_claim_and_recorded_in_turn_started() {
    let mut harness = Harness::new(scripts(), config(|_| {})).await;
    let (handle, _running, items) = blocked(&mut harness, ["a"]).await;
    let profile = ProfileId::from_bytes([9; 16]);
    edit(
        &handle,
        EditCommand::SetOptions {
            item: items[0],
            expected: ItemRevision::INITIAL,
            delivery: None,
            overrides: Some(TurnOverrides {
                profile: Some(profile),
                mode: Some(Mode::Ask),
            }),
        },
    )
    .await;
    stop_running(&handle).await;
    let item = harness.wait_item(items[0], ItemState::is_terminal).await;
    assert_eq!(item.state(), &ItemState::Succeeded);
    let started = events(&handle)
        .await
        .into_iter()
        .find_map(|event| match event {
            SessionEvent::TurnStarted(started) if started.item_id == items[0] => Some(started),
            _ => None,
        })
        .expect("started");
    assert_eq!(started.profile_id, Some(profile));
    assert_eq!(started.mode, Mode::Ask);
}
