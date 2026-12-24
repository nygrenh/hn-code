//! A crash or a shutdown at every step of a summary leaves all of a step or nothing.
use crate::prelude::*;

use std::sync::Arc;

use session::{PlanStanding, Session};
use work_queue::{Effects, QueueLimits};

use super::{
    super::{
        fixtures::{Fault, Rule, Target, exit_of},
        plans::crash::reached,
    },
    *,
};

async fn restored(harness: &Harness) -> Session {
    let snapshot = harness.reader().await.load().await.expect("load");
    Session::restore(snapshot, QueueLimits::default()).expect("restore")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_at_every_commit_leaves_a_root_or_a_closed_run() {
    for fault in [Fault::HangBefore, Fault::HangAfter] {
        for nth in 0.. {
            let (mut harness, handle, _) = talked(vec![text_round(SUMMARY)]).await;
            let rule = Rule::new(Target::Nth(nth), fault.clone());
            harness.store.arm(Arc::clone(&rule));
            let work = async {
                let item = summarise(&handle, None).await;
                harness.wait_item(item, ItemState::is_terminal).await;
            };
            let hit = reached(&rule, work).await;
            harness.crash().await;
            harness
                .store
                .arm(Rule::new(Target::Nth(usize::MAX), fault.clone()));
            let (handle, _exit) = harness.start().await;
            let queued = handle.list_queue(64).await.expect("list").items;
            let commands = queued.iter().filter(|item| {
                matches!(
                    item.payload(),
                    work_queue::ItemPayload::Turn(TurnPayload::Summarise { .. })
                )
            });
            for item in commands {
                // A command the crash left in the queue still runs.
                harness.provider.push(text_round(SUMMARY));
                ended(&harness, item.id()).await;
            }
            let all = events(&handle).await;
            let (roots, failures) = (roots(&all).len(), failures(&all));
            assert_eq!(starts(&all), roots + failures.len(), "commit {nth}");
            assert!(roots <= 1);
            for failure in failures {
                assert_eq!(failure.failure, SummaryFailure::Interrupted);
            }
            assert!(restored(&harness).await.state().open_summary().is_none());
            harness.provider.clear();
            harness.provider.push(text_round("ok"));
            run(&harness, &handle, "go on").await;
            assert_eq!(opening(&harness).contains(SUMMARY), roots == 1);
            if !hit {
                break;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shutdown_interrupts_the_run() {
    let rounds = vec![
        long_round("first"),
        long_round("second"),
        hanging_round(&["## Goal"]),
    ];
    let mut harness = Harness::new(rounds, config(|_| {})).await;
    let (handle, exit) = harness.start().await;
    run(&harness, &handle, "a").await;
    run(&harness, &handle, "b").await;
    let item = summarise(&handle, None).await;
    wait_calls(&harness.provider, 3).await;
    handle.shutdown().await.expect("closed");
    assert_eq!(exit_of(exit).await, Ok(()));
    assert!(matches!(
        harness.item(item).await.state(),
        ItemState::Interrupted {
            effects: Effects::None,
            ..
        }
    ));
    assert!(harness.resources.all_released());
    let (handle, _exit) = harness.start().await;
    let all = events(&handle).await;
    assert_eq!(failures(&all)[0].failure, SummaryFailure::Interrupted);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_waiting_for_an_answer_still_waits_after_a_summary() {
    let mut rounds = plans::planning_rounds();
    rounds.insert(0, long_round("first"));
    rounds.push(text_round(SUMMARY));
    let mut harness = Harness::new(rounds, config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    run(&harness, &handle, "a").await;
    let (_, plan) = plans::plan_turn(&harness, &handle).await;
    let item = summarise(&handle, None).await;
    assert_eq!(ended(&harness, item).await, ItemState::Succeeded);
    let session = restored(&harness).await;
    assert_eq!(session.plan_standing(plan), Some(PlanStanding::Proposed));
}
