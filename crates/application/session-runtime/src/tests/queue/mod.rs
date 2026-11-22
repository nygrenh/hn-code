//! Idempotent enqueue, FIFO order and refused lanes.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use session::SessionEvent;
use tokio::time::timeout;
use work_queue::{
    BackgroundPayload, Delivery, EnqueueCommand, ItemPayload, ItemState, Lane, LaneKey,
    TurnOverrides,
};

use super::fixtures::{
    Harness, WAIT, config, device, enqueue, finished, idempotency_key, text_round, turn_command,
    wait_events,
};
use crate::{EnqueueRequest, ErrorKind};

#[tokio::test(flavor = "multi_thread")]
async fn enqueue_replays_the_same_key_and_rejects_another_command() {
    let mut harness = Harness::new(vec![text_round("reply")], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let key = idempotency_key();
    let request = EnqueueRequest {
        command: turn_command("same"),
        by: device(),
        key,
        uploads: Vec::new(),
    };
    let first = timeout(WAIT, handle.enqueue(request.clone()))
        .await
        .expect("in time")
        .expect("first enqueue");
    assert!(!first.replayed);
    assert!(first.queue_change_seq > 0);
    let replay = timeout(WAIT, handle.enqueue(request))
        .await
        .expect("in time")
        .expect("replay");
    assert!(replay.replayed);
    assert_eq!(replay.item.id(), first.item.id());
    let conflict = EnqueueRequest {
        command: turn_command("different"),
        by: device(),
        key,
        uploads: Vec::new(),
    };
    let error = timeout(WAIT, handle.enqueue(conflict))
        .await
        .expect("in time")
        .expect_err("conflict");
    assert_eq!(error.kind(), ErrorKind::IdempotencyConflict);
    harness
        .wait_item(first.item.id(), ItemState::is_terminal)
        .await;
    let events = wait_events(&handle, |events| !finished(events).is_empty()).await;
    assert_eq!(finished(&events).len(), 1, "the replay queued nothing");
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_turns_start_in_enqueue_order() {
    let mut harness = Harness::new(vec![text_round("reply")], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let mut items = Vec::new();
    for body in ["a", "b", "c"] {
        items.push(enqueue(&handle, body).await);
    }
    let events = wait_events(&handle, |events| finished(events).len() == 3).await;
    let started: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::TurnStarted(started) => Some(started.item_id),
            _ => None,
        })
        .collect();
    assert_eq!(started, items);
}

#[tokio::test(flavor = "multi_thread")]
async fn enqueue_on_a_background_key_other_than_title_is_unsupported() {
    let mut harness = Harness::new(vec![text_round("reply")], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let command = EnqueueCommand::new(
        Lane::Background(LaneKey::new("index").expect("lane key")),
        ItemPayload::Background(BackgroundPayload::GenerateTitle {
            from_turn: session::re_exports::TurnId::from_bytes([5; 16]),
        }),
        TurnOverrides::default(),
        Delivery::NextTurn,
    )
    .expect("background command");
    let request = EnqueueRequest {
        command,
        by: device(),
        key: idempotency_key(),
        uploads: Vec::new(),
    };
    let error = timeout(WAIT, handle.enqueue(request))
        .await
        .expect("in time")
        .expect_err("unsupported");
    assert!(matches!(error.kind(), ErrorKind::Unsupported { .. }));
}
