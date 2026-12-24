//! A crash at every commit around a plan leaves all of a step or nothing.
use crate::prelude::*;

use std::sync::Arc;

use session::{PlanStanding, Session, SessionEvent, re_exports::ItemId};
use tokio::time::timeout;
use work_queue::{ItemState, PlanStart, QueueLimits, StateKind};

use super::{
    super::{
        branches::turn_of,
        fixtures::{
            Fault, Harness, Rule, Target, WAIT, config, enqueue_command, events, text_round,
        },
        retry::try_retry,
    },
    accept, accepting, planning_command, planning_rounds, proposed, request,
};
use crate::SessionHandle;

/// Returns whether the armed commit was reached before `work` ended.
async fn reached(rule: &Rule, work: impl Future<Output = ()>) -> bool {
    tokio::select! {
        hit = timeout(WAIT, rule.hit.notified()) => hit.map(|()| true).expect("in time"),
        () = work => false,
    }
}

async fn restored(harness: &Harness) -> Session {
    let snapshot = harness.reader().await.load().await.expect("load");
    Session::restore(snapshot, QueueLimits::default()).expect("restore")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_is_there_exactly_when_its_script_succeeded() {
    for fault in [Fault::HangBefore, Fault::HangAfter] {
        for nth in 0.. {
            let mut harness = Harness::new(planning_rounds(), config(|_| {})).await;
            let (handle, _exit) = harness.start().await;
            let rule = Rule::new(Target::Nth(nth), fault.clone());
            harness.store.arm(Arc::clone(&rule));
            let work = async {
                let item = enqueue_command(&handle, planning_command()).await;
                harness.wait_item(item, ItemState::is_terminal).await;
            };
            let hit = reached(&rule, work).await;
            harness.crash().await;
            let (handle, _exit) = harness.start().await;
            let events = events(&handle).await;
            let succeeded = events.iter().filter(|event| {
                matches!(event, SessionEvent::ToolCallCompleted(end)
                    if end.status == session::re_exports::ToolStatus::Ok)
            });
            assert_eq!(proposed(&events).len(), succeeded.count(), "commit {nth}");
            if !hit {
                break;
            }
        }
    }
}

/// Crashes at commit `nth` after the answer; returns whether it was reached.
async fn crash_at(nth: usize, fault: Fault, model: bool, start: PlanStart) -> bool {
    let mut rounds = planning_rounds();
    rounds.push(text_round("done"));
    let mut harness = Harness::new(rounds, config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let (leaf, plan) = super::plan_turn(&harness, &handle).await;
    harness.crash().await;
    Arc::get_mut(&mut harness.models)
        .expect("no actor")
        .no_profile = !model;
    let (handle, _exit) = harness.start().await;

    let rule = Rule::new(Target::Nth(nth), fault);
    harness.store.arm(Arc::clone(&rule));
    let answer = request(plan, leaf, accepting(start, None));
    let work = async {
        let answered = handle.respond_plan(answer.clone()).await.expect("accepted");
        let session::PlanDecision::Accepted { item, .. } = answered.decision else {
            panic!("the plan was accepted");
        };
        harness.wait_item(item, ItemState::is_terminal).await;
    };
    let hit = reached(&rule, work).await;
    harness.crash().await;
    // A commit that was not reached must not hit the turns below.
    let never = Rule::new(Target::Nth(usize::MAX), Fault::HangBefore);
    harness.store.arm(never);

    Arc::get_mut(&mut harness.models)
        .expect("no actor")
        .no_profile = false;
    let (handle, _exit) = harness.start().await;
    // The client repeats its request: the answer is the stored one, or a first one.
    let answered = timeout(WAIT, handle.respond_plan(answer))
        .await
        .expect("in time");
    let session::PlanDecision::Accepted { item, .. } = answered.expect("accepted").decision else {
        panic!("the plan was accepted");
    };
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    let session = restored(&harness).await;
    assert_eq!(session.plan_standing(plan), Some(PlanStanding::Accepted));
    assert_carried_out(&harness, &handle, item, row.state(), start).await;
    hit
}

/// Checks the one turn of `item`, retried when the crash or a missing model ended it.
async fn assert_carried_out(
    harness: &Harness,
    handle: &SessionHandle,
    item: ItemId,
    state: &ItemState,
    start: PlanStart,
) {
    let stored = events(handle).await;
    let decisions = stored
        .iter()
        .filter(|event| matches!(event, SessionEvent::PlanDecided(_)));
    assert_eq!(decisions.count(), 1);
    let first = turn_of(&stored, item);
    assert_eq!(first.start.root.is_some(), start == PlanStart::Fresh);
    if state.kind() == StateKind::Succeeded {
        return;
    }
    let retried = try_retry(handle, item).await.expect("retry").item.id();
    let row = harness.wait_item(retried, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
    let again = turn_of(&events(handle).await, retried);
    assert_eq!((again.plan_id, again.start), (first.plan_id, first.start));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_and_its_work_survive_a_crash_at_every_commit() {
    for (fault, start) in [
        (Fault::HangBefore, PlanStart::Fresh),
        (Fault::HangAfter, PlanStart::Continue),
    ] {
        for model in [true, false] {
            for nth in 0.. {
                if !crash_at(nth, fault.clone(), model, start).await {
                    assert!(nth >= 2, "the answer and the claim were reached");
                    break;
                }
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_start_runs_after_a_restart() {
    let mut rounds = planning_rounds();
    rounds.push(text_round("done"));
    let mut harness = Harness::new(rounds, config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let (leaf, plan) = super::plan_turn(&harness, &handle).await;
    let held = Arc::clone(&harness.resources.session_active)
        .acquire_many_owned(4)
        .await
        .expect("open");
    let item = accept(&handle, plan, leaf, PlanStart::Continue).await;
    harness.crash().await;
    drop(held);
    let (_handle, _exit) = harness.start().await;
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
}
