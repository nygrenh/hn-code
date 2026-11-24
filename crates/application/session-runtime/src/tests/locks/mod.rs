//! The worktree lock table (reads shared, writes and processes exclusive) and the wait
//! phases a turn reports while a tool or round waits.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use agent::{Effect as ToolEffect, EffectSet as ToolEffects};
use event_records::Effect;
use runtime_base::CancellationToken;
use session::re_exports::{EffectSet, ItemId};
use tokio::{
    sync::{RwLock, mpsc},
    time::timeout,
};
use turn_engine::TurnPhase;
use work_queue::{ItemState, StateKind, StopScope};

use super::{
    fixtures::{
        Act, FakeTool, Harness, Run, SLOTS, WAIT, config, device, enqueue, idempotency_key,
        subscribe, text_round, tool_round,
    },
    workspace::{execute, submit},
};
use crate::{
    DeltaMode, ErrorKind, StopRequest, Subscription, SubscriptionItem,
    port::lock_mode,
    workspace::{LockMode, WorkspaceCtx},
};

fn effects(list: &[Effect]) -> EffectSet {
    list.iter()
        .fold(EffectSet::from_bits(0), |set, effect| set.with(*effect))
}

#[test]
fn reads_take_the_worktree_shared_and_writes_or_processes_exclusive() {
    let table = [
        (vec![], None),
        (vec![Effect::Network], None),
        (vec![Effect::ReadWorkspace], Some(LockMode::Shared)),
        (vec![Effect::WriteWorkspace], Some(LockMode::Exclusive)),
        (vec![Effect::RunProcess], Some(LockMode::Exclusive)),
        (
            vec![Effect::ReadWorkspace, Effect::WriteWorkspace],
            Some(LockMode::Exclusive),
        ),
        (
            vec![Effect::ReadWorkspace, Effect::RunProcess],
            Some(LockMode::Exclusive),
        ),
    ];
    for (list, mode) in table {
        assert_eq!(lock_mode(effects(&list)), mode, "{list:?}");
    }
}

fn ctx(harness: &Harness) -> WorkspaceCtx {
    let (requests, _) = mpsc::channel(1);
    WorkspaceCtx {
        workspace: Arc::clone(&harness.workspace) as _,
        resources: Arc::clone(&harness.resources) as _,
        project: harness.ports().project,
        lock: Arc::new(RwLock::new(())),
        requests,
        // Prepared, so no acquire needs the actor.
        prepared: Arc::new(AtomicBool::new(true)),
        resource_wait: Duration::from_millis(100),
        op_deadline: WAIT,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn shared_guards_coexist_and_exclude_a_writer_until_released() {
    let harness = Harness::new(Vec::new(), config(|_| {})).await;
    let ctx = ctx(&harness);
    let item = ItemId::from_bytes([5; 16]);
    let cancel = CancellationToken::new();
    let first = ctx.acquire(LockMode::Shared, item, &cancel).await;
    let second = ctx.acquire(LockMode::Shared, item, &cancel).await;
    assert!(first.is_ok() && second.is_ok(), "two readers at once");
    let writer = ctx
        .acquire(LockMode::Exclusive, item, &cancel)
        .await
        .expect_err("a writer waits for readers");
    assert_eq!(writer.kind(), ErrorKind::WorkspaceBusy);
    drop((first, second));
    let exclusive = ctx
        .acquire(LockMode::Exclusive, item, &cancel)
        .await
        .expect("free once readers left");
    for mode in [LockMode::Shared, LockMode::Exclusive] {
        let blocked = ctx.acquire(mode, item, &cancel).await;
        assert!(
            matches!(&blocked, Err(error) if error.kind() == ErrorKind::WorkspaceBusy),
            "{mode:?} waits for the writer"
        );
    }
    drop(exclusive);
    ctx.acquire(LockMode::Shared, item, &cancel)
        .await
        .expect("free once the writer left");
}

/// Collects the phases published until nothing arrives for a moment.
async fn phases(subscription: &mut Subscription) -> Vec<TurnPhase> {
    let mut phases = Vec::new();
    while let Ok(Ok(Some(item))) = timeout(Duration::from_millis(300), subscription.next()).await {
        if let SubscriptionItem::Progress { phase, .. } = item {
            phases.push(phase);
        }
    }
    phases
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_waiting_for_the_worktree_reports_waiting_for_workspace() {
    let scripts = vec![tool_round("c1", "read", "{}"), text_round("done")];
    let mut harness = Harness::new(
        scripts,
        config(|parts| parts.resource_wait_max = Duration::from_millis(300)),
    )
    .await;
    harness.with_tools(vec![Arc::new(FakeTool::new(
        "read",
        ToolEffects::from(ToolEffect::ReadWorkspace),
        Act::Reply,
    ))]);
    *harness.executor.run.lock().expect("lock") = Run::Hang(Vec::new());
    let (handle, _exit) = harness.start().await;
    let job = submit(&handle, execute()).await;
    harness
        .wait_item(job, |state| state == &ItemState::Running)
        .await;
    let mut live = subscribe(&handle, 0, None, DeltaMode::On).await;
    let turn = enqueue(&handle, "read while busy").await;
    harness.wait_item(turn, ItemState::is_terminal).await;
    assert!(
        phases(&mut live)
            .await
            .contains(&TurnPhase::WaitingForWorkspace)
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
async fn a_round_waiting_for_its_model_slot_reports_waiting_for_resource_only_then() {
    let mut harness = Harness::new(vec![text_round("done")], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let mut live = subscribe(&handle, 0, None, DeltaMode::On).await;
    let free = enqueue(&handle, "free").await;
    harness.wait_item(free, ItemState::is_terminal).await;
    let uncontended = phases(&mut live).await;
    assert!(uncontended.contains(&TurnPhase::WaitingForModel));
    assert!(!uncontended.contains(&TurnPhase::WaitingForResource));

    let slots = u32::try_from(SLOTS).expect("small");
    let held = Arc::clone(&harness.resources.model)
        .acquire_many_owned(slots)
        .await
        .expect("all model slots");
    let waiting = enqueue(&handle, "waits").await;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        if let Ok(Some(SubscriptionItem::Progress { phase, .. })) =
            timeout(WAIT, live.next()).await.expect("progress in time")
            && phase == TurnPhase::WaitingForResource
        {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline);
    }
    drop(held);
    let row = harness.wait_item(waiting, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
}
