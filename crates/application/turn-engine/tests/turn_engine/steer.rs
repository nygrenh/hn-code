//! Steer boundaries: before every provider call, never after the last one.

use std::{sync::Arc, time::Duration};

use agent::ChatMessage;
use hn_code_turn_engine::{Outcome, TurnFact};
use session::re_exports::ItemId;

use crate::fixtures::*;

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
    assert!(messages.iter().any(
        |message| matches!(message, ChatMessage::User { text } if text.contains("never ran"))
    ));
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
async fn steer_at_child_boundary_drains_running_children_and_rejects_later_admissions() {
    let reader = Arc::new(FakeTool::new(
        "read",
        read_effects(),
        Duration::from_secs(60),
        Behavior::SleepReply(Duration::from_secs(20)),
    ));
    let mut steps = script_steps("parent", &[("read", "{}"), ("read", "{}")]);
    steps.extend(script_steps("omitted", &[("read", "{}")]));
    steps.push(finish(agent::FinishReason::ToolUse));
    let provider = FakeProvider::new(vec![steps, text_round("done")]);
    let port = FakePort::new("hi");
    port.edit(|state| {
        state.steer_after_native_start = Some(Steer {
            item: STEER,
            from_round: 2,
            text: "steer",
        })
    });
    let report = run_default(&provider, vec![reader.clone()], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(report.delivered_steer, [STEER]);
    assert_eq!(reader.invocations(), 1);
    assert_eq!(
        completed_statuses(&port),
        [session::re_exports::ToolStatus::Ok]
    );
    assert!(port.facts().iter().any(|fact| matches!(fact, TurnFact::RoundAdmissionClosed { round: 1, admission } if admission.admitted == 1 && admission.cutoff == Some(event_records::RoundCutoff::Steer))));
    assert!(report.wall >= Duration::from_secs(20));
}
