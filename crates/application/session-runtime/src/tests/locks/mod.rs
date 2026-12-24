//! The folder lock table (reads shared, writes and processes exclusive) and the wait
//! phases a turn reports while a tool or round waits.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{sync::Arc, time::Duration};

use agent::{Effect as ToolEffect, EffectSet as ToolEffects};
use event_records::Effect;
use session::re_exports::EffectSet;
use tokio::time::timeout;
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
    project_folder::{FolderLock, LockMode},
};

fn effects(list: &[Effect]) -> EffectSet {
    list.iter()
        .fold(EffectSet::from_bits(0), |set, effect| set.with(*effect))
}

#[test]
fn reads_take_the_folder_shared_and_writes_or_processes_exclusive() {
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

#[tokio::test(flavor = "multi_thread")]
async fn shared_guards_coexist_and_exclude_a_writer_until_released() {
    let lock = FolderLock::new(Duration::from_millis(100));
    let first = lock.acquire(LockMode::Shared).await;
    let second = lock.acquire(LockMode::Shared).await;
    assert!(first.is_ok() && second.is_ok(), "two readers at once");
    let writer = lock
        .acquire(LockMode::Exclusive)
        .await
        .expect_err("a writer waits for readers");
    assert_eq!(writer.kind(), ErrorKind::WorkspaceBusy);
    drop((first, second));
    let exclusive = lock
        .acquire(LockMode::Exclusive)
        .await
        .expect("free once readers left");
    for mode in [LockMode::Shared, LockMode::Exclusive] {
        let blocked = lock.acquire(mode).await;
        assert!(
            matches!(&blocked, Err(error) if error.kind() == ErrorKind::WorkspaceBusy),
            "{mode:?} waits for the writer"
        );
    }
    drop(exclusive);
    lock.acquire(LockMode::Shared)
        .await
        .expect("free once the writer left");
}

#[tokio::test]
async fn an_enqueued_read_is_ahead_of_a_later_writer_and_a_dropped_ticket_leaves_the_queue() {
    let lock = FolderLock::new(Duration::from_secs(5));
    let holder = lock.acquire(LockMode::Shared).await.expect("holder");
    // The read joins the queue before the writer, so the writer waits for it.
    let read = lock.enqueue(LockMode::Shared);
    let write = lock.enqueue(LockMode::Exclusive);
    let late_read = lock.enqueue(LockMode::Shared);
    let read = read
        .acquire()
        .await
        .expect("a shared read ahead of the writer");
    let write = tokio::spawn(write.acquire());
    tokio::task::yield_now().await;
    assert!(!write.is_finished(), "the writer waits for both readers");
    drop(holder);
    assert!(!write.is_finished(), "one reader still holds the folder");
    drop(read);
    let write = timeout(WAIT, write)
        .await
        .expect("writer granted")
        .expect("joined")
        .expect("writer guard");
    drop(late_read);
    drop(write);
    lock.acquire(LockMode::Exclusive)
        .await
        .expect("a dropped ticket frees the queue");
}

#[tokio::test]
async fn a_ticket_times_out_counted_from_enqueue() {
    let lock = FolderLock::new(Duration::from_millis(80));
    let holder = lock.acquire(LockMode::Exclusive).await.expect("holder");
    let ticket = lock.enqueue(LockMode::Shared);
    tokio::time::sleep(Duration::from_millis(150)).await;
    let error = ticket.acquire().await.expect_err("past the wait bound");
    assert_eq!(error.kind(), ErrorKind::WorkspaceBusy);
    drop(holder);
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
async fn a_tool_waiting_for_the_folder_reports_waiting_for_workspace() {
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

async fn wait_phase(live: &mut Subscription, wanted: TurnPhase) {
    timeout(WAIT, async {
        while let Some(item) = live.next().await.expect("item") {
            if matches!(item, SubscriptionItem::Progress { phase, .. } if phase == wanted) {
                return;
            }
        }
        panic!("the subscription ended");
    })
    .await
    .expect("phase in time");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_round_in_the_queue_of_its_model_says_so_also_to_a_client_that_comes_later() {
    let mut harness = Harness::new(vec![text_round("done")], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let mut live = subscribe(&handle, 0, None, DeltaMode::On).await;
    let free = enqueue(&handle, "free").await;
    harness.wait_item(free, ItemState::is_terminal).await;
    let uncontended = phases(&mut live).await;
    assert!(uncontended.contains(&TurnPhase::WaitingForModel));
    let queued = TurnPhase::QueuedForModel { ahead: 1 };
    assert!(!uncontended.contains(&queued));

    let slots = u32::try_from(SLOTS).expect("small");
    let held = Arc::clone(&harness.resources.model)
        .acquire_many_owned(slots)
        .await
        .expect("all model slots");
    let waiting = enqueue(&handle, "waits").await;
    wait_phase(&mut live, queued).await;
    let mut later = subscribe(&handle, 0, None, DeltaMode::On).await;
    wait_phase(&mut later, queued).await;
    drop(held);
    let row = harness.wait_item(waiting, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
}
