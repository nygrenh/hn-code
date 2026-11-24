//! The workspace lane: Execute, Commit, Apply, lazy preparation, crashes and Stop.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::{Arc, atomic::Ordering};

use session::{
    SessionEvent, WorkspaceActionEnd,
    re_exports::{Effects, ItemId},
};
use tokio::{sync::Semaphore, time::timeout};
use work_queue::{
    ApplyStrategy, ApplyTarget, Argv, CommitMessage, Delivery, EnqueueCommand, ExecuteCommand,
    ExecuteTimeout, ItemPayload, ItemState, Lane, StateKind, StopScope, TurnOverrides, WorkingDir,
    WorkspacePayload,
};

use super::fixtures::{
    HEAD, Harness, Run, WAIT, config, decode, device, events, idempotency_key, next, subscribe,
    wait_events,
};
use crate::{DeltaMode, EnqueueRequest, SessionHandle, SpoolKey, StopRequest, SubscriptionItem};

pub(crate) fn workspace_command(payload: WorkspacePayload) -> EnqueueCommand {
    EnqueueCommand::new(
        Lane::Workspace,
        ItemPayload::Workspace(payload),
        TurnOverrides::default(),
        Delivery::NextTurn,
    )
    .expect("workspace command")
}

pub(crate) fn execute() -> EnqueueCommand {
    workspace_command(WorkspacePayload::Execute(ExecuteCommand {
        argv: Argv::new(vec!["make".to_owned(), "test".to_owned()]).expect("argv"),
        cwd: WorkingDir::new("").expect("cwd"),
        timeout: ExecuteTimeout::from_millis(60_000).expect("timeout"),
    }))
}

pub(crate) async fn submit(handle: &SessionHandle, command: EnqueueCommand) -> ItemId {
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

fn finished_ends(events: &[SessionEvent]) -> Vec<WorkspaceActionEnd> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::WorkspaceActionFinished(finished) => Some(finished.end),
            _ => None,
        })
        .collect()
}

fn prepared_count(events: &[SessionEvent]) -> usize {
    events
        .iter()
        .filter(|event| matches!(event, SessionEvent::WorkspacePrepared(_)))
        .count()
}

#[tokio::test(flavor = "multi_thread")]
async fn execute_prepares_the_worktree_streams_output_and_succeeds() {
    let mut harness = Harness::new(Vec::new(), config(|_| {})).await;
    *harness.executor.run.lock().expect("lock") = Run::Exit(b"built\n".to_vec(), 0);
    let (handle, _exit) = harness.start().await;
    let mut live = subscribe(&handle, 0, None, DeltaMode::On).await;
    let item = submit(&handle, execute()).await;
    // A subscriber that catches up past the finish drops the chunk; the preview has it.
    loop {
        let received = next(&mut live).await;
        if let SubscriptionItem::ToolOutput(output) = &received {
            assert_eq!(output.tool_call_id, SpoolKey::from(item).as_tool_call());
            assert_eq!(output.offset, 0);
            assert_eq!(output.data, b"built\n");
            break;
        }
        let finished = decode(&received).into_iter().find_map(|event| match event {
            SessionEvent::WorkspaceActionFinished(finished) if finished.item_id == item => {
                Some(finished)
            }
            _ => None,
        });
        if let Some(finished) = finished {
            assert_eq!(finished.output_preview.as_str(), "built\n");
            break;
        }
    }
    harness
        .wait_item(item, |state| state == &ItemState::Succeeded)
        .await;
    let events = events(&handle).await;
    assert_eq!(prepared_count(&events), 1);
    assert_eq!(finished_ends(&events), vec![WorkspaceActionEnd::Succeeded]);
    assert!(harness.worktree().is_dir());
    assert!(harness.resources.all_released());
    let spools = harness.blob_store().spool_keys().await.expect("spools");
    assert!(spools.is_empty(), "spool unlinked after the commit");
}

#[tokio::test(flavor = "multi_thread")]
async fn failing_execute_records_its_exit_code_as_a_workspace_failure() {
    let mut harness = Harness::new(Vec::new(), config(|_| {})).await;
    *harness.executor.run.lock().expect("lock") = Run::Exit(b"boom".to_vec(), 2);
    let (handle, _exit) = harness.start().await;
    let item = submit(&handle, execute()).await;
    let row = harness
        .wait_item(item, |state| state.kind() == StateKind::Failed)
        .await;
    assert!(matches!(row.state(), ItemState::Failed { .. }));
    let events = events(&handle).await;
    let exit = events.iter().find_map(|event| match event {
        SessionEvent::WorkspaceActionFinished(finished) => Some(finished.exit_code),
        _ => None,
    });
    assert_eq!(exit, Some(Some(2)));
}

#[tokio::test(flavor = "multi_thread")]
async fn commit_and_apply_record_revisions_and_release_the_repo_lock() {
    let mut harness = Harness::new(Vec::new(), config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let commit = submit(
        &handle,
        workspace_command(WorkspacePayload::Commit {
            message: CommitMessage::new("save").expect("message"),
        }),
    )
    .await;
    let apply = submit(
        &handle,
        workspace_command(WorkspacePayload::Apply {
            target: ApplyTarget::DefaultBranch,
            strategy: ApplyStrategy::FastForward,
        }),
    )
    .await;
    harness
        .wait_item(commit, |state| state == &ItemState::Succeeded)
        .await;
    harness
        .wait_item(apply, |state| state == &ItemState::Succeeded)
        .await;
    assert_eq!(harness.workspace.commits.load(Ordering::SeqCst), 1);
    assert_eq!(harness.workspace.applies.load(Ordering::SeqCst), 1);
    let events = events(&handle).await;
    let after = events.iter().find_map(|event| match event {
        SessionEvent::WorkspaceActionFinished(finished) => finished.revision_after.clone(),
        _ => None,
    });
    assert_eq!(after.as_ref().map(|rev| rev.as_str()), Some(HEAD));
    assert!(harness.resources.all_released());
}

#[tokio::test(flavor = "multi_thread")]
async fn workspace_prepared_is_idempotent_across_restart() {
    let mut harness = Harness::new(Vec::new(), config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let first = submit(&handle, execute()).await;
    harness
        .wait_item(first, |state| state == &ItemState::Succeeded)
        .await;
    handle.shutdown().await.expect("shutdown");
    let (handle, _exit) = harness.start().await;
    let second = submit(&handle, execute()).await;
    harness
        .wait_item(second, |state| state == &ItemState::Succeeded)
        .await;
    assert_eq!(harness.workspace.prepares(), 1);
    assert_eq!(prepared_count(&events(&handle).await), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn crash_during_prepare_interrupts_the_item_and_the_next_prepare_reattaches() {
    let mut harness = Harness::new(Vec::new(), config(|_| {})).await;
    let gate = Arc::new(Semaphore::new(0));
    *harness.workspace.gate.lock().expect("lock") = Some(Arc::clone(&gate));
    let (handle, _exit) = harness.start().await;
    let first = submit(&handle, execute()).await;
    harness
        .wait_item(first, |state| state == &ItemState::Running)
        .await;
    harness.crash().await;
    std::fs::create_dir_all(harness.worktree()).expect("half-made worktree");
    *harness.workspace.gate.lock().expect("lock") = None;
    let (handle, _exit) = harness.start().await;
    assert_eq!(
        harness.item(first).await.state().kind(),
        StateKind::Interrupted
    );
    let second = submit(&handle, execute()).await;
    harness
        .wait_item(second, |state| state == &ItemState::Succeeded)
        .await;
    assert_eq!(prepared_count(&events(&handle).await), 1);
    gate.close();
}

#[tokio::test(flavor = "multi_thread")]
async fn crash_between_workspace_attempt_start_and_finish_is_interrupted_possible_with_its_spool() {
    let mut harness = Harness::new(Vec::new(), config(|_| {})).await;
    *harness.executor.run.lock().expect("lock") = Run::Hang(b"partial".to_vec());
    let (handle, _exit) = harness.start().await;
    let mut live = subscribe(&handle, 0, None, DeltaMode::On).await;
    let item = submit(&handle, execute()).await;
    while !matches!(next(&mut live).await, SubscriptionItem::ToolOutput(_)) {}
    harness.crash().await;
    let (handle, _exit) = harness.start().await;
    let row = harness.item(item).await;
    assert!(matches!(
        row.state(),
        ItemState::Interrupted {
            effects: Effects::Possible,
            ..
        }
    ));
    let events = events(&handle).await;
    assert!(matches!(
        finished_ends(&events)[..],
        [WorkspaceActionEnd::Interrupted {
            effects: Effects::Possible
        }]
    ));
    let finished = events
        .iter()
        .find_map(|event| match event {
            SessionEvent::WorkspaceActionFinished(finished) => Some(finished.clone()),
            _ => None,
        })
        .expect("finished");
    assert!(finished.output.is_some(), "the crashed spool is the output");
    assert_eq!(finished.output_preview.as_str(), "partial");
    assert_eq!(
        harness.executor.calls.load(Ordering::SeqCst),
        1,
        "not re-run"
    );
    let spools = harness.blob_store().spool_keys().await.expect("spools");
    assert!(spools.is_empty(), "the crashed spool is removed on open");
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_of_a_running_execute_records_it_stopped() {
    let mut harness = Harness::new(Vec::new(), config(|_| {})).await;
    *harness.executor.run.lock().expect("lock") = Run::Hang(b"partial".to_vec());
    let (handle, _exit) = harness.start().await;
    let item = submit(&handle, execute()).await;
    harness
        .wait_item(item, |state| state == &ItemState::Running)
        .await;
    let accepted = handle
        .stop(StopRequest {
            scope: StopScope::Item(item),
            by: device(),
            key: idempotency_key(),
        })
        .await
        .expect("stop");
    assert_eq!(
        accepted.targets.first().map(|target| target.state),
        Some(StateKind::Stopping)
    );
    harness
        .wait_item(item, |state| state.kind() == StateKind::Stopped)
        .await;
    assert_eq!(
        finished_ends(&events(&handle).await),
        vec![WorkspaceActionEnd::Stopped]
    );
    assert!(harness.resources.all_released());
}

#[tokio::test(flavor = "multi_thread")]
async fn late_joiner_gets_the_running_output_tail_at_its_offset() {
    let mut harness = Harness::new(Vec::new(), config(|_| {})).await;
    *harness.executor.run.lock().expect("lock") = Run::Hang(b"so far".to_vec());
    let (handle, _exit) = harness.start().await;
    let item = submit(&handle, execute()).await;
    let mut first = subscribe(&handle, 0, None, DeltaMode::On).await;
    loop {
        if let SubscriptionItem::ToolOutput(_) = next(&mut first).await {
            break;
        }
    }
    let mut late = subscribe(&handle, 0, None, DeltaMode::On).await;
    let tail = loop {
        if let SubscriptionItem::ToolOutput(chunk) = next(&mut late).await {
            break chunk;
        }
    };
    assert_eq!(tail.tool_call_id, SpoolKey::from(item).as_tool_call());
    assert_eq!((tail.offset, tail.data.as_slice()), (0, &b"so far"[..]));
    handle
        .stop(StopRequest {
            scope: StopScope::Everything,
            by: device(),
            key: idempotency_key(),
        })
        .await
        .expect("stop");
}
