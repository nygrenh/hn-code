//! Which files a turn changed: one snapshot before its first write, recorded at its end.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{sync::Arc, sync::atomic::Ordering};

use agent::{Effect, EffectSet};
use folder::{ChangeKind, ChangedFile, Changes};
use session::{ApprovalDecision, SessionEvent, TurnFinished, re_exports::ApprovalId};

use super::fixtures::{
    Act, FakeTool, Harness, Step, config, device, enqueue, idempotency_key, text_round, tool_round,
    wait_events,
};
use crate::{RespondApprovalRequest, SessionHandle};

fn tool(name: &str, effect: Effect) -> Arc<dyn agent::Tool> {
    Arc::new(FakeTool::new(name, EffectSet::from(effect), Act::Reply))
}

/// Runs one turn that calls `names` in order, and returns how it was recorded.
async fn turn(harness: &mut Harness) -> (SessionHandle, TurnFinished) {
    harness.with_tools(vec![
        tool("read", Effect::ReadWorkspace),
        tool("write", Effect::WriteWorkspace),
    ]);
    let (handle, _exit) = harness.start().await;
    enqueue(&handle, "go").await;
    let mut answered = Vec::new();
    loop {
        let seen = wait_events(&handle, |events| {
            events.iter().any(|event| match event {
                SessionEvent::TurnFinished(_) => true,
                SessionEvent::ApprovalRequested(asked) => !answered.contains(&asked.approval_id),
                _ => false,
            })
        })
        .await;
        for event in seen {
            match event {
                SessionEvent::TurnFinished(finished) => return (handle, *finished),
                SessionEvent::ApprovalRequested(asked)
                    if !answered.contains(&asked.approval_id) =>
                {
                    answered.push(asked.approval_id);
                    approve(&handle, asked.approval_id).await;
                }
                _ => {}
            }
        }
    }
}

async fn approve(handle: &SessionHandle, approval: ApprovalId) {
    let request = RespondApprovalRequest {
        approval,
        decision: ApprovalDecision::Approve { remember: None },
        by: device(),
        key: idempotency_key(),
    };
    handle.respond_approval(request).await.expect("approved");
}

fn one_change() -> Changes {
    Changes {
        files: vec![ChangedFile {
            path: "src/main.rs".to_owned(),
            change: ChangeKind::Modified,
            insertions: 2,
            deletions: 1,
        }],
        patch: b"patch".to_vec(),
    }
}

fn scripts(tools: &[&str]) -> Vec<Vec<Step>> {
    let mut rounds: Vec<_> = tools
        .iter()
        .enumerate()
        .map(|(index, name)| tool_round(&format!("c{index}"), name, "{}"))
        .collect();
    rounds.push(text_round("done"));
    rounds
}

#[tokio::test(flavor = "multi_thread")]
async fn a_writing_turn_records_its_changes_from_one_snapshot() {
    let mut harness = Harness::new(scripts(&["write", "write"]), config(|_| {})).await;
    *harness.tracker.changes.lock().expect("lock") = one_change();
    let (_handle, finished) = turn(&mut harness).await;
    let changes = finished.changes.expect("changes");
    assert_eq!(
        (changes.files_total, changes.insertions, changes.deletions),
        (1, 2, 1)
    );
    assert_eq!(
        changes
            .files
            .as_slice()
            .first()
            .expect("file")
            .path
            .as_str(),
        "src/main.rs"
    );
    assert_eq!(changes.blob.size, 5);
    assert_eq!(harness.tracker.snapshots.load(Ordering::SeqCst), 1);
    assert_eq!(harness.tracker.comparisons.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reading_turn_never_looks_at_the_folder() {
    let mut harness = Harness::new(scripts(&["read"]), config(|_| {})).await;
    *harness.tracker.changes.lock().expect("lock") = one_change();
    let (_handle, finished) = turn(&mut harness).await;
    assert_eq!(finished.changes, None);
    assert_eq!(harness.tracker.snapshots.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_tracker_leaves_the_turn_without_a_record() {
    let mut harness = Harness::new(scripts(&["write"]), config(|_| {})).await;
    harness.tracker.failing.store(true, Ordering::SeqCst);
    let (_handle, finished) = turn(&mut harness).await;
    assert_eq!(finished.changes, None);
    assert_eq!(finished.end, session::TurnEnd::Completed);
    assert_eq!(harness.tracker.comparisons.load(Ordering::SeqCst), 0);
}
