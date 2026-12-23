//! Turn tool calls: folder locks, resource waits, spools across crashes, deltas.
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
            SessionEvent::ToolCallCompleted(completed) if completed.child_digest.is_none() => {
                Some(completed.status)
            }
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
async fn crash_after_read_started_is_interrupted_without_effects_and_with_spool() {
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
                effects: Effects::None,
                ..
            }
        ),
        "{state:?}"
    );
    let events = events(&handle).await;
    let completed = events
        .iter()
        .find_map(|event| match event {
            SessionEvent::ToolCallCompleted(completed) if completed.child_digest.is_none() => {
                Some(completed.clone())
            }
            _ => None,
        })
        .expect("completed");
    assert_eq!(completed.status, ToolStatus::Interrupted);
    assert_eq!(completed.partial_effects, Effects::None);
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
    let turn = enqueue(&handle, "hold the folder").await;
    wait_events(&handle, |events| {
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::ToolCallStarted(started) if started.deadline_class == event_records::ToolDeadline::Native))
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
    assert_eq!(
        (seq, json),
        (1, super::fixtures::script_args("read", "{\"path\":\"x\"}"))
    );
    harness
        .wait_item(item, |state| state == &ItemState::Succeeded)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_reads_share_the_folder_and_close_independently() {
    let scripts = vec![
        super::fixtures::script_round("two", serde_json::json!([["read", "{}"], ["read", "{}"]])),
        text_round("done"),
    ];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let tool = Arc::new(FakeTool::new(
        "read",
        EffectSet::from(Effect::ReadWorkspace),
        Act::Gate(gate.clone()),
    ));
    harness.with_tools(vec![tool.clone()]);
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "two reads").await;
    timeout(WAIT, async {
        while tool.invoked.load(std::sync::atomic::Ordering::SeqCst) != 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("both reads started");
    gate.add_permits(2);
    harness
        .wait_item(item, |state| state == &ItemState::Succeeded)
        .await;
    let events = events(&handle).await;
    assert_eq!(tool_statuses(&events), [ToolStatus::Ok, ToolStatus::Ok]);
    assert!(events.iter().any(|event| matches!(event, SessionEvent::ToolCallCompleted(completed) if completed.child_digest.as_ref().is_some_and(|digest| digest.total == 2 && digest.peak_open == 2))));
}

#[tokio::test(flavor = "multi_thread")]
async fn script_store_success_is_inherited_and_failed_updates_are_discarded() {
    let scripts = vec![
        super::fixtures::script_round("put", serde_json::json!({"put":"one"})),
        super::fixtures::script_round("failed", serde_json::json!({"put":"two", "fail":true})),
        text_round("first"),
        super::fixtures::script_round("load", serde_json::json!({"load":"one"})),
        text_round("second"),
    ];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let first = enqueue(&handle, "store it").await;
    harness
        .wait_item(first, |state| state == &ItemState::Succeeded)
        .await;
    let second = enqueue(&handle, "load it").await;
    harness
        .wait_item(second, |state| state == &ItemState::Succeeded)
        .await;
    let events = events(&handle).await;
    let parents: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::ToolCallCompleted(completed) if completed.child_digest.is_some() => {
                Some(completed)
            }
            _ => None,
        })
        .collect();
    assert_eq!(parents.len(), 3);
    assert!(parents[0].store_manifest.is_some());
    assert!(parents[1].store_manifest.is_none());
    assert_eq!(parents[2].status, ToolStatus::Ok);
    assert_eq!(
        parents[2].capture.as_ref().expect("capture").retained_bytes,
        14
    );
    let output = parents[2].output.as_ref().expect("output");
    assert_eq!(output.size, 14);
}
