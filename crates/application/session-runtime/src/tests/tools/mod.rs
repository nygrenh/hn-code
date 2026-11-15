//! Turn tool calls: worktree locks, resource waits, spools across crashes, deltas.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{sync::Arc, time::Duration};

use agent::{Effect, EffectSet};
use session::{
    SessionEvent,
    re_exports::{Effects, ToolStatus},
};
use tokio::time::{sleep, timeout};
use work_queue::{ItemState, StateKind, StopScope};

use super::{
    fixtures::{
        Act, FakeTool, Harness, Run, Step, WAIT, config, device, enqueue, events, idempotency_key,
        next, subscribe, text_round, tool_round, wait_events,
    },
    workspace::{execute, submit},
};
use crate::{DeltaMode, SpoolKey, StopRequest, SubscriptionItem};

fn tool_statuses(events: &[SessionEvent]) -> Vec<ToolStatus> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::ToolCallCompleted(completed) => Some(completed.status),
            _ => None,
        })
        .collect()
}

fn reader(act: Act) -> Arc<dyn agent::Tool> {
    Arc::new(FakeTool::new(
        "read",
        EffectSet::from(Effect::ReadWorkspace),
        act,
    ))
}

#[tokio::test(flavor = "multi_thread")]
async fn crash_after_tool_call_started_is_interrupted_possible_with_the_spool_attached() {
    let scripts = vec![tool_round("c1", "read", "{}")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    harness.with_tools(vec![reader(Act::SpoolAndHang(b"half of it".to_vec()))]);
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "read it").await;
    let mut live = subscribe(&handle, 0, None, DeltaMode::On).await;
    let chunk = loop {
        if let SubscriptionItem::ToolOutput(chunk) = next(&mut live).await {
            break chunk;
        }
    };
    assert_eq!(chunk.data, b"half of it");
    harness.crash().await;
    let (handle, _exit) = harness.start().await;
    let state = harness.item(item).await.state().clone();
    assert!(
        matches!(
            state,
            ItemState::Interrupted {
                effects: Effects::Possible,
                ..
            }
        ),
        "{state:?}"
    );
    let events = events(&handle).await;
    let completed = events
        .iter()
        .find_map(|event| match event {
            SessionEvent::ToolCallCompleted(completed) => Some(completed.clone()),
            _ => None,
        })
        .expect("completed");
    assert_eq!(completed.status, ToolStatus::Interrupted);
    assert_eq!(completed.partial_effects, Effects::Possible);
    assert!(completed.output_truncated);
    let output = completed.output.expect("spool attached as output");
    assert_eq!(output.size, 10);
    assert_eq!(completed.output_preview.as_str(), "half of it");
    let spools = harness.blob_store().spool_keys().await.expect("spools");
    assert!(spools.is_empty(), "spool unlinked after recovery");
}

#[tokio::test(flavor = "multi_thread")]
async fn tool_waiting_past_resource_wait_max_completes_workspace_busy_and_the_turn_continues() {
    let scripts = vec![tool_round("c1", "read", "{}"), text_round("carried on")];
    let mut harness = Harness::new(
        scripts,
        config(|parts| parts.resource_wait_max = Duration::from_millis(200)),
    )
    .await;
    harness.with_tools(vec![reader(Act::Reply)]);
    *harness.executor.run.lock().expect("lock") = Run::Hang(Vec::new());
    let (handle, _exit) = harness.start().await;
    let job = submit(&handle, execute()).await;
    harness
        .wait_item(job, |state| state == &ItemState::Running)
        .await;
    let turn = enqueue(&handle, "read while busy").await;
    harness
        .wait_item(turn, |state| state == &ItemState::Succeeded)
        .await;
    assert_eq!(
        tool_statuses(&events(&handle).await),
        vec![ToolStatus::WorkspaceBusy]
    );
    handle
        .stop(StopRequest {
            scope: StopScope::Everything,
            by: device(),
            key: idempotency_key(),
        })
        .await
        .expect("stop");
    harness
        .wait_item(job, |state| state.kind() == StateKind::Stopped)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn workspace_item_waiting_past_resource_wait_max_fails_workspace_busy() {
    let scripts = vec![tool_round("c1", "read", "{}")];
    let mut harness = Harness::new(
        scripts,
        config(|parts| parts.resource_wait_max = Duration::from_millis(200)),
    )
    .await;
    harness.with_tools(vec![reader(Act::SpoolAndHang(b"x".to_vec()))]);
    let (handle, _exit) = harness.start().await;
    let turn = enqueue(&handle, "hold the worktree").await;
    wait_events(&handle, |events| {
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::ToolCallStarted(_)))
    })
    .await;
    let job = submit(&handle, execute()).await;
    let row = harness
        .wait_item(job, |state| state.kind() == StateKind::Failed)
        .await;
    assert!(matches!(
        row.state(),
        ItemState::Failed {
            class: work_queue::FailureClass::WorkspaceBusy,
            ..
        }
    ));
    handle
        .stop(StopRequest {
            scope: StopScope::Item(turn),
            by: device(),
            key: idempotency_key(),
        })
        .await
        .expect("stop");
    harness
        .wait_item(turn, |state| state.kind() == StateKind::Stopped)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn turns_with_tools_and_workspace_items_interleave_without_deadlock() {
    const ROUNDS: usize = 8;
    let mut scripts: Vec<Vec<Step>> = Vec::new();
    for round in 0..ROUNDS {
        scripts.push(tool_round(&format!("c{round}"), "read", "{}"));
        scripts.push(text_round("ok"));
    }
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    harness.with_tools(vec![reader(Act::Reply)]);
    let (handle, _exit) = harness.start().await;
    let mut items = Vec::new();
    for round in 0..ROUNDS {
        items.push(enqueue(&handle, &format!("turn {round}")).await);
        items.push(submit(&handle, execute()).await);
    }
    let all = async {
        for item in &items {
            harness
                .wait_item(*item, |state| state == &ItemState::Succeeded)
                .await;
        }
    };
    timeout(WAIT, all).await.expect("no deadlock");
    let events = events(&handle).await;
    assert_eq!(tool_statuses(&events), vec![ToolStatus::Ok; ROUNDS]);
    assert!(harness.resources.all_released());
}

#[tokio::test(flavor = "multi_thread")]
async fn tool_argument_deltas_are_forwarded_numbered_per_call() {
    let scripts = vec![
        tool_round("c1", "read", "{\"path\":\"x\"}"),
        text_round("ok"),
    ];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    harness.with_tools(vec![reader(Act::Reply)]);
    let (handle, _exit) = harness.start().await;
    let mut live = subscribe(&handle, 0, None, DeltaMode::On).await;
    let item = enqueue(&handle, "read").await;
    let (seq, json) = loop {
        if let SubscriptionItem::ToolArgs {
            delta_seq,
            json_text,
            ..
        } = next(&mut live).await
        {
            break (delta_seq, json_text);
        }
    };
    assert_eq!((seq, json.as_str()), (1, "{\"path\":\"x\"}"));
    harness
        .wait_item(item, |state| state == &ItemState::Succeeded)
        .await;
}
