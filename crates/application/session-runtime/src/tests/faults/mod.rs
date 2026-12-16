//! Store faults: crashes inside recovery and between a blob write and its commit, a
//! rejected oversized event, a corrupt chain, a foreign database and full inboxes.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{collections::HashSet, sync::Arc, sync::atomic::Ordering, time::Duration};

use blobs::{BlobStore, GcRequest};
use futures_util::FutureExt;
use session::{
    SessionEvent, SessionKey, TurnEnd,
    re_exports::{
        BlobDigest, Content, Effects, InterruptReason, MasterId, SessionId, StopScope, Timestamp,
    },
};
use tokio::time::timeout;
use work_queue::{FailureClass, ItemState};

use super::fixtures::{
    Fault, Harness, Rule, Target, WAIT, config, device, enqueue, events, exit_of, finished,
    hanging_round, idempotency_key, key, text_round, turn_command,
};
use crate::{EnqueueRequest, ErrorKind, Inbox, RuntimeEntity, StopRequest};

fn recovered(events: &[SessionEvent]) -> usize {
    events
        .iter()
        .filter(|event| matches!(event, SessionEvent::Recovered(_)))
        .count()
}

/// Leaves a turn running in the database, as a crash mid-turn does.
async fn crashed_mid_turn() -> (Harness, session::re_exports::ItemId) {
    let mut harness = Harness::new(vec![hanging_round(&["half"])], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "go").await;
    harness
        .wait_item(item, |state| state == &ItemState::Running)
        .await;
    harness.crash().await;
    (harness, item)
}

/// Opens until the armed fault fires, then drops the open as a crash would.
async fn crash_during_open(harness: &Harness, rule: &Rule) {
    tokio::select! {
        opened = harness.try_open() => panic!("open finished: {:?}", opened.map(drop)),
        () = timeout(WAIT, rule.hit.notified()).map(|hit| hit.expect("fault in time")) => {}
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_actor_with_queued_work_closes_cleanly() {
    let mut harness = Harness::new(vec![hanging_round(&["half"])], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    enqueue(&handle, "go").await;
    let queued = enqueue(&handle, "later").await;
    harness.crash().await;
    let (actor, _handle) = harness.try_open().await.expect("open actor");
    harness.owner.cancel();
    let ended = timeout(WAIT, Box::pin(actor.run()))
        .await
        .expect("run in time");
    ended.expect("clean close");
    assert_eq!(harness.item(queued).await.state(), &ItemState::Queued);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_during_a_claim_interrupts_the_item() {
    let mut harness = Harness::new(vec![text_round("unused")], config(|_| {})).await;
    let (handle, exit) = harness.start().await;
    let token = harness.owner.token().clone();
    harness
        .store
        .arm(Rule::new(Target::TurnStarted, Fault::Cancel(token)));
    let item = enqueue(&handle, "go").await;
    assert_eq!(exit_of(exit).await, Ok(()));
    assert_eq!(
        harness.item(item).await.state(),
        &ItemState::Interrupted {
            effects: Effects::None,
            reason: InterruptReason::Shutdown
        }
    );
}

async fn assert_recovered_once(harness: &mut Harness, item: session::re_exports::ItemId) {
    let (handle, _exit) = harness.start().await;
    assert_eq!(
        harness.item(item).await.state(),
        &ItemState::Interrupted {
            effects: Effects::None,
            reason: InterruptReason::Crash
        }
    );
    let events = events(&handle).await;
    assert_eq!(recovered(&events), 1);
    assert!(matches!(
        finished(&events)[..],
        [finished] if matches!(finished.end, TurnEnd::Interrupted { .. })
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_before_the_recovery_commit_reruns_recovery_once_on_reopen() {
    let (mut harness, item) = crashed_mid_turn().await;
    let rule = Rule::new(Target::Recovery, Fault::HangBefore);
    harness.store.arm(Arc::clone(&rule));
    crash_during_open(&harness, &rule).await;
    assert_eq!(
        harness.item(item).await.state(),
        &ItemState::Running,
        "nothing of the recovery committed"
    );
    assert_recovered_once(&mut harness, item).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_after_the_recovery_commit_does_not_recover_again() {
    let (mut harness, item) = crashed_mid_turn().await;
    let rule = Rule::new(Target::Recovery, Fault::HangAfter);
    harness.store.arm(Arc::clone(&rule));
    crash_during_open(&harness, &rule).await;
    assert_recovered_once(&mut harness, item).await;
}

fn blob_of(events: &[SessionEvent]) -> Vec<BlobDigest> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::BlockCompleted(block) => match &block.content {
                Content::Blob { blob, .. } => Some(blob.digest),
                Content::Inline(_) => None,
            },
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_after_a_blob_write_leaves_an_orphan_that_gc_removes_and_no_reference() {
    let long = |letter: &str| letter.repeat(30 * 1024);
    let mut harness = Harness::new(
        vec![text_round(&long("a")), text_round(&long("b"))],
        config(|_| {}),
    )
    .await;
    let (handle, _exit) = harness.start().await;
    let first = enqueue(&handle, "one").await;
    harness.wait_item(first, ItemState::is_terminal).await;
    let kept = blob_of(&events(&handle).await);
    assert_eq!(kept.len(), 1, "the first reply is a referenced blob");
    let rule = Rule::new(Target::BlockCompleted, Fault::HangBefore);
    harness.store.arm(Arc::clone(&rule));
    enqueue(&handle, "two").await;
    timeout(WAIT, rule.hit.notified())
        .await
        .expect("blob written and commit reached");
    harness.crash().await;

    let (handle, _exit) = harness.start().await;
    assert_eq!(
        blob_of(&events(&handle).await),
        kept,
        "no reference to the orphan"
    );
    let store = harness.blob_store();
    let referenced: HashSet<BlobDigest> = kept.iter().copied().collect();
    let request = GcRequest::new(referenced, Duration::ZERO, Timestamp::now().expect("clock"));
    let report = store.collect_garbage(request).await.expect("gc");
    let [orphan] = report.removed() else {
        panic!("exactly the orphan is collected: {:?}", report.removed());
    };
    let reader = harness.reader().await;
    assert_eq!(reader.blob(*orphan).await.expect("read"), None);
    assert!(!reader.blob_authorised(*orphan).await.expect("read"));
    for digest in &kept {
        assert!(store.exists(*digest).await.expect("exists"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_oversized_event_at_commit_fails_the_turn_internal_and_leaves_the_chain() {
    let mut harness = Harness::new(vec![text_round("fine")], config(|_| {})).await;
    let rule = Rule::new(
        Target::BlockCompleted,
        Fault::Fail(session::ErrorKind::LimitExceeded {
            limit: session::SessionLimit::EventSize,
        }),
    );
    harness.store.arm(Arc::clone(&rule));
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "go").await;
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert!(
        matches!(row.state(), ItemState::Failed { class, .. } if *class == FailureClass::Internal),
        "{:?}",
        row.state()
    );
    let events = events(&handle).await;
    // Only the completion's partial block follows; the rejected final one never landed.
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, SessionEvent::BlockCompleted(block) if !block.partial)),
        "the rejected event never reached the chain"
    );
    assert!(matches!(
        finished(&events)[..],
        [finished] if matches!(finished.end, TurnEnd::Failed { .. })
    ));
    assert!(harness.resources.all_released());
}

#[tokio::test(flavor = "multi_thread")]
async fn open_over_a_chain_with_an_unknown_kind_is_corrupt_and_commits_nothing() {
    let mut harness = Harness::new(Vec::new(), config(|_| {})).await;
    harness.store.unknown_kind.store(true, Ordering::SeqCst);
    let error = harness.try_open().await.expect_err("corrupt chain refused");
    assert!(matches!(
        error.kind(),
        ErrorKind::Session {
            kind: session::ErrorKind::Corrupt {
                entity: session::SessionEntity::Event,
                ..
            }
        }
    ));
    harness.store.unknown_kind.store(false, Ordering::SeqCst);
    let (handle, _exit) = harness.start().await;
    assert_eq!(recovered(&events(&handle).await), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn open_of_another_sessions_or_masters_database_is_not_found() {
    let mut harness = Harness::new(Vec::new(), config(|_| {})).await;
    let foreign = [
        SessionKey {
            session_id: SessionId::from_bytes([9; 16]),
            ..key()
        },
        SessionKey {
            master_id: MasterId::from_bytes([9; 32]),
            ..key()
        },
    ];
    for other in foreign {
        let error = harness.try_open_as(other).await.expect_err("foreign db");
        assert_eq!(
            error.kind(),
            ErrorKind::NotFound {
                entity: RuntimeEntity::Session
            }
        );
    }
    let (handle, _exit) = harness.start().await;
    assert_eq!(recovered(&events(&handle).await), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_work_or_control_inbox_answers_busy() {
    let harness = Harness::new(
        Vec::new(),
        config(|parts| {
            parts.work_inbox = 1;
            parts.control_inbox = 1;
        }),
    )
    .await;
    // The actor never runs, so the first message of each inbox stays queued.
    let (_actor, handle) = harness.try_open().await.expect("open");
    let enqueue = || {
        handle.enqueue(EnqueueRequest {
            command: turn_command("x"),
            by: device(),
            key: idempotency_key(),
            uploads: Vec::new(),
        })
    };
    assert!(enqueue().now_or_never().is_none(), "first fills the inbox");
    let error = enqueue().await.expect_err("work inbox full");
    assert_eq!(error.kind(), ErrorKind::Busy { inbox: Inbox::Work });
    let stop = || {
        handle.stop(StopRequest {
            scope: StopScope::RunningTurn,
            by: device(),
            key: idempotency_key(),
        })
    };
    assert!(stop().now_or_never().is_none(), "first fills the inbox");
    let error = stop().await.expect_err("control inbox full");
    assert_eq!(
        error.kind(),
        ErrorKind::Busy {
            inbox: Inbox::Control
        }
    );
}
