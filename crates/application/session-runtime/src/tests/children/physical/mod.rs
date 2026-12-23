//! Physical work that outlives its call fences the session.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use agent::Effect;
use serde_json::json;
use session::{
    ActorInstance, OpenMode, SessionEvent, SessionStore,
    re_exports::{Timestamp, ToolStatus},
};
use session_sqlite::SqliteSessionStore;
use tokio::{
    sync::Semaphore,
    time::{sleep, timeout},
};
use work_queue::{ItemState, StateKind, StopScope};

use super::super::{
    fixtures::{
        Act, DRAIN, Harness, Run, WAIT, config, enqueue, events, exit_of, finished, script_round,
        text_round, wait_events,
    },
    stop::stop,
    turn::timeout_shutdown,
    workspace::{execute, submit},
};
use super::{allow_writes, children, parents, tool};

#[tokio::test(flavor = "multi_thread")]
async fn a_stuck_write_fences_the_folder_across_actor_replacement() {
    let release = Arc::new(Semaphore::new(0));
    let scripts = vec![script_round("stuck", json!([["write", "{}"]]))];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let act = Act::Stuck(Arc::clone(&release));
    harness.with_tools(vec![tool("write", Effect::WriteWorkspace, act)]);
    let (handle, exit) = harness.start().await;
    allow_writes(&harness, &handle).await;
    let item = enqueue(&handle, "write").await;
    let operations = harness.operations.clone();
    timeout(WAIT, async {
        while !operations.is_active() {
            sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("the write began");
    let command = submit(&handle, execute()).await;
    stop(&handle, StopScope::RunningTurn).await;
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state().kind(), StateKind::Stopped);
    let ended = wait_events(&handle, |events| !finished(events).is_empty()).await;
    assert!(finished(&ended)[0].cleanup_incomplete);
    assert_eq!(children(&ended)[0].status, ToolStatus::Interrupted);
    assert_eq!(parents(&ended)[0].status, ToolStatus::Interrupted);

    sleep(DRAIN).await;
    assert_eq!(harness.executor.calls.load(Ordering::SeqCst), 0);
    timeout_shutdown(&handle).await;
    assert_eq!(exit_of(exit).await, Ok(()));
    let db = SessionStore::open(&SqliteSessionStore::new(), &harness.path, OpenMode::Writer)
        .await
        .expect("open");
    let instance = ActorInstance::from_bytes([9; 16]);
    let lease = db
        .acquire(instance, Timestamp::now().expect("clock"))
        .await
        .expect("lease");
    assert!(!lease.prior_clean(), "closed clean with work running");
    drop(db);

    let (handle, _exit) = harness.start().await;
    sleep(DRAIN).await;
    assert!(harness.operations.is_active());
    assert_eq!(harness.executor.calls.load(Ordering::SeqCst), 0);
    release.add_permits(1);
    harness
        .wait_item(command, |state| state == &ItemState::Succeeded)
        .await;
    assert_eq!(harness.executor.calls.load(Ordering::SeqCst), 1);
    assert_eq!(finished(&events(&handle).await).len(), 1);
}

/// Waits for the notice of a command that could not be cleaned up.
async fn closed_notice(harness: &Harness) -> exec::ClosedNotice {
    timeout(WAIT, async {
        loop {
            let notice = harness.executor.closed.lock().expect("lock").take();
            if let Some(notice) = notice {
                return notice;
            }
            sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("the command failed")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_command_completes_only_once_its_processes_are_gone() {
    let scripts = vec![
        script_round("run", json!([["run", "{}"]])),
        text_round("done"),
    ];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    *harness.executor.run.lock().expect("lock") = Run::Uncleaned;
    harness.with_tools(vec![tool("run", Effect::ReadWorkspace, Act::Execute)]);
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "run").await;
    let closed = closed_notice(&harness).await;
    sleep(Duration::from_millis(50)).await;
    assert!(harness.operations.is_active());
    assert!(children(&events(&handle).await).is_empty());
    assert!(closed());
    harness
        .wait_item(item, |state| state == &ItemState::Succeeded)
        .await;
    assert_eq!(
        children(&events(&handle).await)[0].status,
        ToolStatus::Error
    );
    assert!(!harness.operations.is_active());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_user_command_holds_the_folder_until_its_processes_are_gone() {
    let mut harness = Harness::new(Vec::new(), config(|_| {})).await;
    *harness.executor.run.lock().expect("lock") = Run::Uncleaned;
    let (handle, _exit) = harness.start().await;
    let first = submit(&handle, execute()).await;
    harness
        .wait_item(first, |state| state.kind() == StateKind::Failed)
        .await;
    *harness.executor.run.lock().expect("lock") = Run::Exit(Vec::new(), 0);
    let second = submit(&handle, execute()).await;
    sleep(DRAIN).await;
    assert_eq!(harness.executor.calls.load(Ordering::SeqCst), 1);
    let closed = closed_notice(&harness).await;
    assert!(closed());
    harness
        .wait_item(second, |state| state == &ItemState::Succeeded)
        .await;
}
