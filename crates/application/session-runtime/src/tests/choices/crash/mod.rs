//! A restart at any point asks once, loses no answer, and never chooses by itself.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use super::{
    super::{
        fixtures::{Fault, Rule, Target},
        plans::crash::reached,
    },
    *,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_while_waiting_changes_nothing() {
    let (mut harness, handle, _) = switched(vec![text_round(SUMMARY)]).await;
    let item = summarise(&handle, None).await;
    let choice = question(&handle).await;
    for shutdown in [false, true] {
        if shutdown {
            drop(handle.shutdown().await);
        }
        harness.crash().await;
        let (handle, _exit) = harness.start().await;
        assert_eq!(question(&handle).await, choice);
        settle().await;
        assert_eq!(asked(&handle).await.len(), 1);
        assert_eq!(harness.item(item).await.state(), &ItemState::Queued);
        drop(occupy(&harness).await);
    }
    assert_eq!(harness.provider.calls(), 2);
    harness.crash().await;
    let (handle, _exit) = harness.start().await;
    answer(&handle, choice, SummaryWriter::Old).await;
    assert_eq!(ended(&harness, item).await, ItemState::Succeeded);
}

/// Crashes at commit `nth` counted from the command; returns whether it was reached.
async fn crash_at(nth: usize, fault: Fault, writer: SummaryWriter) -> bool {
    let (mut harness, handle, _) = switched(vec![text_round(SUMMARY); 16]).await;
    let rule = Rule::new(Target::Nth(nth), fault.clone());
    harness.store.arm(Arc::clone(&rule));
    let work = async {
        let item = summarise(&handle, None).await;
        let choice = question(&handle).await;
        answer(&handle, choice, writer).await;
        harness.wait_item(item, ItemState::is_terminal).await;
    };
    let hit = reached(&rule, work).await;
    harness.crash().await;
    harness.store.arm(Rule::new(Target::Nth(usize::MAX), fault));
    let (handle, _exit) = harness.start().await;
    if commands(&handle).await.is_empty() {
        summarise(&handle, None).await;
    }
    // A question the crash left unanswered is answered now; an answer is not asked for again.
    let mut open = None;
    for item in commands(&handle).await {
        loop {
            let status = handle.status().current();
            if status.pending_choice.is_some() && status.pending_choice != open {
                open = status.pending_choice;
                answer(&handle, open.expect("open"), writer).await;
            }
            if harness.item(item).await.state().is_terminal() {
                break;
            }
            sleep(Duration::from_millis(5)).await;
        }
    }
    assert_eq!(asked(&handle).await.len(), 1, "commit {nth}");
    let chosen = match writer {
        SummaryWriter::Old => "fake-model",
        SummaryWriter::New => "small",
    };
    let writers = writers(&handle).await;
    assert!(writers.iter().all(|writer| writer == chosen), "{writers:?}");
    hit
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_at_every_commit_keeps_the_question_or_its_answer() {
    for writer in [SummaryWriter::Old, SummaryWriter::New] {
        for fault in [Fault::HangBefore, Fault::HangAfter] {
            for nth in 0.. {
                if !Box::pin(crash_at(nth, fault.clone(), writer)).await {
                    break;
                }
            }
        }
    }
}
