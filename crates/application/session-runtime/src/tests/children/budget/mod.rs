//! The turn budget over approval and folder waits of concurrent children.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{sync::Arc, time::Duration};

use agent::Effect;
use serde_json::json;
use session::{ApprovalDecision, SessionEvent, re_exports::ApprovalId};
use tokio::{sync::Semaphore, time::sleep};
use turn_engine::{TurnConfig, TurnConfigParts};
use work_queue::{ItemState, StateKind, StopScope};

use super::super::{
    approval::approve,
    fixtures::{
        Act, Harness, WAIT, config, device, enqueue, events, finished, script_round, text_round,
        wait_events,
    },
    stop::stop,
};
use super::tool;
use crate::{ActorConfig, RespondApprovalRequest};

/// What the turn may run; the approval waits alone are longer.
const BUDGET: Duration = Duration::from_millis(3000);
/// How long both approvals are pending, and then the second alone.
const PENDING: Duration = Duration::from_millis(1600);
/// Time that must be charged.
const CHARGED: Duration = Duration::from_millis(300);

/// How the pause ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Exit {
    Approve,
    Deny,
    Stop,
}

fn limits() -> ActorConfig {
    config(|parts| {
        parts.stop_drain_deadline = WAIT;
        parts.turn = TurnConfig::try_new(TurnConfigParts {
            stop_drain_deadline: WAIT,
            turn_active_budget: BUDGET,
            ..TurnConfigParts::default()
        })
        .expect("turn config");
    })
}

fn pending(events: &[SessionEvent]) -> Vec<ApprovalId> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::ApprovalRequested(request) => Some(request.approval_id),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn overlapping_approval_waits_are_credited_once_and_folder_waits_are_charged() {
    tokio::join!(
        ended_by(Exit::Approve),
        ended_by(Exit::Deny),
        ended_by(Exit::Stop)
    );
}

/// Two writes ask at once, are answered one after the other, and `exit` ends the pause.
async fn ended_by(exit: Exit) {
    let folder = Arc::new(Semaphore::new(0));
    let ask = json!([
        ["hold", "{}"],
        ["write", "{\"n\":1}"],
        ["write", "{\"n\":2}"]
    ]);
    let scripts = vec![
        script_round("run", json!([["slow", "{}"]])),
        script_round("ask", ask),
        text_round("done"),
    ];
    let mut harness = Harness::new(scripts, limits()).await;
    harness.with_tools(vec![
        tool("slow", Effect::ReadWorkspace, Act::Take(CHARGED)),
        tool(
            "hold",
            Effect::ReadWorkspace,
            Act::Gate(Arc::clone(&folder)),
        ),
        tool("write", Effect::WriteWorkspace, Act::Reply),
    ]);
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "write twice").await;
    let asked = wait_events(&handle, |events| pending(events).len() == 2).await;
    let approvals = pending(&asked);
    sleep(PENDING).await;
    // The first write now waits for the folder while the second still asks.
    handle
        .respond_approval(approve(approvals[0], device()))
        .await
        .expect("approved");
    sleep(PENDING).await;
    let last = approve(approvals[1], device());
    let (expected, charged) = match exit {
        Exit::Approve => {
            handle.respond_approval(last).await.expect("approved");
            // Both writes wait for the folder; nothing asks.
            sleep(CHARGED).await;
            (StateKind::Succeeded, CHARGED * 2)
        }
        Exit::Deny => {
            let deny = RespondApprovalRequest {
                decision: ApprovalDecision::Deny { reason: None },
                ..last
            };
            handle.respond_approval(deny).await.expect("denied");
            (StateKind::Succeeded, CHARGED)
        }
        Exit::Stop => {
            stop(&handle, StopScope::RunningTurn).await;
            (StateKind::Stopped, CHARGED)
        }
    };
    folder.add_permits(1);
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state().kind(), expected, "{exit:?}");
    let events = events(&handle).await;
    let end = finished(&events)[0];
    let (active, wall) = (
        Duration::from_millis(end.active_ms),
        Duration::from_millis(end.wall_ms),
    );
    assert!(active >= charged, "{exit:?}: credited twice, {active:?}");
    assert!(
        active + PENDING * 2 <= wall + Duration::from_millis(2),
        "{exit:?}: {active:?} of {wall:?}"
    );
}
