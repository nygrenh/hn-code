//! Steer boundaries: before every provider call, never after the last one.

use std::{sync::Arc, time::Duration};

use agent::{ChatMessage, re_exports::CancellationToken};
use hn_code_turn_engine::Outcome;
use session::re_exports::{FailureClass, ItemId, Mode};

use crate::{deadlines::class, fixtures::*};

const STEER: ItemId = ItemId::from_bytes([9; 16]);

#[tokio::test(start_paused = true)]
async fn steer_pending_at_the_first_boundary_is_delivered_before_round_one() {
    let provider = FakeProvider::new(vec![text_round("ok")]);
    let port = FakePort::new("hi");
    port.edit(|state| {
        state.steer.push(Steer {
            item: STEER,
            from_round: 1,
            text: "use rust",
        })
    });
    let report = run_default(&provider, Vec::new(), &port).await;
    assert_eq!(report.delivered_steer, [STEER]);
    assert!(report.undelivered_steer.is_empty());
    let messages = provider.requests()[0].messages().to_vec();
    assert!(matches!(&messages[1], ChatMessage::User { text } if text == "use rust"));
}

#[tokio::test(start_paused = true)]
async fn steer_arriving_during_a_tool_round_is_delivered_at_the_next_boundary() {
    let tool = Arc::new(FakeTool::new(
        "read",
        read_effects(),
        Duration::from_secs(5),
        Behavior::Reply("ok"),
    ));
    let provider = FakeProvider::new(vec![tool_round("c1", "read"), text_round("ok")]);
    let port = FakePort::new("hi");
    port.edit(|state| {
        state.steer.push(Steer {
            item: STEER,
            from_round: 2,
            text: "also tests",
        })
    });
    let report = run_default(&provider, vec![tool], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(report.delivered_steer, [STEER]);
    assert_eq!(port.state.lock().expect("lock").boundaries, [1, 2]);
    let messages = provider.requests()[1].messages().to_vec();
    // user, assistant(tool call), tool result, then the steer before round 2.
    assert!(matches!(messages.last(), Some(ChatMessage::User { text }) if text == "also tests"));
    assert!(matches!(&messages[2], ChatMessage::ToolResult { .. }));
}

#[tokio::test(start_paused = true)]
async fn steer_pending_with_no_boundary_left_is_reported_undelivered() {
    let provider = FakeProvider::new(vec![text_round("ok")]);
    let port = FakePort::new("hi");
    port.edit(|state| {
        state.steer.push(Steer {
            item: STEER,
            from_round: 2,
            text: "late",
        })
    });
    let report = run_default(&provider, Vec::new(), &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert!(report.delivered_steer.is_empty());
    assert_eq!(report.undelivered_steer, [STEER]);
}

#[tokio::test(start_paused = true)]
async fn steer_pending_at_the_round_limit_is_reported_undelivered() {
    let tool = Arc::new(FakeTool::new(
        "read",
        read_effects(),
        Duration::from_secs(5),
        Behavior::Reply("ok"),
    ));
    let provider = FakeProvider::new(vec![tool_round("c1", "read")]);
    let port = FakePort::new("hi");
    port.edit(|state| {
        state.steer.push(Steer {
            item: STEER,
            from_round: 2,
            text: "late",
        })
    });
    let config = config(|p| p.max_tool_rounds = 1);
    let report = run(
        &provider,
        vec![tool],
        &port,
        spec(Mode::Agent, config),
        CancellationToken::new(),
    )
    .await;
    assert_eq!(class(&report), FailureClass::RoundLimit);
    assert_eq!(report.undelivered_steer, [STEER]);
}
