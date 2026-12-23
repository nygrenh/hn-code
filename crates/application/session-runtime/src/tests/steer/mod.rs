//! Steer through the actor: delivery at a tool-round boundary, revert in place.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use agent::{Effect, EffectSet};
use session::SessionEvent;
use tokio::{sync::Semaphore, time::timeout};
use work_queue::{
    Delivery, EnqueueCommand, ItemPayload, ItemState, Lane, MessageContent, TurnMessage,
    TurnOverrides, TurnPayload,
};

use super::{
    edits::{started_items, stop_running},
    fixtures::{
        Act, FakeTool, Harness, WAIT, config, device, enqueue, events, hanging_round,
        idempotency_key, text_round, tool_round, wait_events,
    },
};
use crate::{EnqueueRequest, SessionHandle};

pub(super) async fn steer(handle: &SessionHandle, body: &str) -> session::re_exports::ItemId {
    let message = TurnMessage::new(MessageContent::inline(body).expect("inline"), Vec::new())
        .expect("message");
    let command = EnqueueCommand::new(
        Lane::Turn,
        ItemPayload::Turn(TurnPayload::Turn(message)),
        TurnOverrides::default(),
        Delivery::Steer,
    )
    .expect("steer command");
    timeout(
        WAIT,
        handle.enqueue(EnqueueRequest {
            command,
            by: device(),
            key: idempotency_key(),
            uploads: Vec::new(),
        }),
    )
    .await
    .expect("enqueue in time")
    .expect("enqueue")
    .item
    .id()
}

#[tokio::test(flavor = "multi_thread")]
async fn steer_is_delivered_at_the_next_tool_round_boundary() {
    let gate = Arc::new(Semaphore::new(0));
    let scripts = vec![tool_round("c1", "read", "{}"), text_round("done")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    harness.with_tools(vec![Arc::new(FakeTool::new(
        "read",
        EffectSet::from(Effect::ReadWorkspace),
        Act::Gate(Arc::clone(&gate)),
    ))]);
    let (handle, _exit) = harness.start().await;
    let turn = enqueue(&handle, "read it").await;
    wait_events(&handle, |events| {
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::ToolCallStarted(started) if started.deadline_class == event_records::ToolDeadline::Native))
    })
    .await;
    let steered = steer(&handle, "also check the docs").await;
    assert_eq!(harness.item(steered).await.state(), &ItemState::Queued);
    gate.add_permits(1);
    harness.wait_item(turn, ItemState::is_terminal).await;
    let row = harness.item(steered).await;
    let events = events(&handle).await;
    let delivered = events
        .iter()
        .find_map(|event| match event {
            SessionEvent::SteerDelivered(delivered) => Some(delivered.clone()),
            _ => None,
        })
        .expect("delivered");
    assert_eq!(delivered.item_id, steered);
    assert_eq!(delivered.before_round, 2);
    assert!(matches!(row.state(), ItemState::Delivered { turn } if *turn == delivered.turn_id));
    assert_eq!(started_items(&events), vec![turn], "no turn of its own");
}

#[tokio::test(flavor = "multi_thread")]
async fn undelivered_steer_reverts_in_place_and_runs_as_a_normal_turn() {
    let scripts = vec![hanging_round(&["held"]), text_round("reply")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let running = enqueue(&handle, "hold").await;
    harness
        .wait_item(running, |state| state == &ItemState::Running)
        .await;
    let steered = steer(&handle, "steer").await;
    let after = enqueue(&handle, "after").await;
    stop_running(&handle).await;
    let events = wait_events(&handle, |events| started_items(events).len() == 3).await;
    assert_eq!(started_items(&events), vec![running, steered, after]);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, SessionEvent::SteerDelivered(_)))
    );
    let row = harness.wait_item(steered, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
    assert_eq!(
        row.delivery(),
        Delivery::NextTurn,
        "reverted to a normal turn"
    );
}
