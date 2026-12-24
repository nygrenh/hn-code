//! A turn that waits for an answer holds nothing, and gets everything back before it goes on.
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
use session::{SessionEvent, re_exports::ToolStatus};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::{Instant, sleep, timeout},
};
use turn_engine::{TurnConfig, TurnConfigParts, TurnPhase};
use work_queue::{ItemState, StateKind, StopScope};

use super::{
    approval::{approve, pending_approval},
    children::tool,
    fixtures::{
        Act, DRAIN, Exit, FakeTool, Harness, SLOTS, WAIT, config, device, enqueue, events, exit_of,
        finished, script_round, subscribe, text_round, tool_round,
    },
    stop::stop,
    turn::timeout_shutdown,
    workspace::{execute, submit},
};
use crate::{ActorConfig, DeltaMode, SessionHandle, Subscription, SubscriptionItem};

/// A turn that asks whether it may write.
async fn asking(
    config: ActorConfig,
) -> (Harness, SessionHandle, Exit, session::re_exports::ItemId) {
    let scripts = vec![tool_round("c1", "write", "{}"), text_round("done")];
    let mut harness = Harness::new(scripts, config).await;
    harness.with_tools(vec![tool("write", Effect::WriteWorkspace, Act::Reply)]);
    let (handle, exit) = harness.start().await;
    let item = enqueue(&handle, "edit").await;
    pending_approval(&handle).await;
    (harness, handle, exit, item)
}

/// Takes every `session-active` permit, which needs the parked turn to have returned its own.
pub(super) async fn occupy(harness: &Harness) -> OwnedSemaphorePermit {
    let slots = Arc::clone(&harness.resources.session_active);
    let all = u32::try_from(SLOTS).expect("small");
    timeout(WAIT, slots.acquire_many_owned(all))
        .await
        .expect("a parked turn holds no session-active")
        .expect("open")
}

/// Waits until the turn says that it stands in line for its slot.
async fn in_line(live: &mut Subscription) {
    let seen = async {
        loop {
            let item = live.next().await.expect("read").expect("open");
            if let SubscriptionItem::Progress { phase, .. } = item
                && phase == TurnPhase::WaitingForResource
            {
                return;
            }
        }
    };
    timeout(WAIT, seen).await.expect("in line in time");
}

/// An approved call that cannot go on, because other sessions hold every permit.
async fn approved_in_line(
    config: ActorConfig,
) -> (
    Harness,
    SessionHandle,
    Exit,
    session::re_exports::ItemId,
    OwnedSemaphorePermit,
) {
    let (harness, handle, exit, item) = asking(config).await;
    let others = occupy(&harness).await;
    let mut live = subscribe(&handle, 0, None, DeltaMode::On).await;
    let approval = pending_approval(&handle).await;
    handle
        .respond_approval(approve(approval, device()))
        .await
        .expect("approved");
    in_line(&mut live).await;
    (harness, handle, exit, item, others)
}

fn started(events: &[SessionEvent]) -> usize {
    let start = |event: &&SessionEvent| matches!(event, SessionEvent::ToolCallStarted(_));
    events.iter().filter(start).count()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_turn_holds_no_permit_and_no_folder() {
    let (harness, handle, _exit, item) = asking(config(|_| {})).await;
    drop(occupy(&harness).await);
    assert!(harness.resources.all_released(), "no model permit either");
    // The command needs the folder for itself and a permit of its own.
    let job = submit(&handle, execute()).await;
    harness
        .wait_item(job, |state| state == &ItemState::Succeeded)
        .await;
    assert_eq!(
        handle.status().current().status,
        session::SessionStatus::AwaitingApproval
    );
    let approval = pending_approval(&handle).await;
    handle
        .respond_approval(approve(approval, device()))
        .await
        .expect("approved");
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_keeps_its_permit_while_another_of_its_calls_works() {
    let gate = Arc::new(Semaphore::new(0));
    let both = json!([["read", "{}"], ["write", "{}"]]);
    let scripts = vec![script_round("both", both), text_round("done")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    harness.with_tools(vec![
        tool("read", Effect::ReadWorkspace, Act::Gate(Arc::clone(&gate))),
        tool("write", Effect::WriteWorkspace, Act::Reply),
    ]);
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "both").await;
    let approval = pending_approval(&handle).await;
    sleep(Duration::from_millis(100)).await;
    let free = || harness.resources.session_active.available_permits();
    assert_eq!(free(), SLOTS - 1, "the read still runs");
    gate.add_permits(1);
    drop(occupy(&harness).await);
    handle
        .respond_approval(approve(approval, device()))
        .await
        .expect("approved");
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_during_a_call_gives_the_permit_back() {
    let gate = Act::Gate(Arc::new(Semaphore::new(0)));
    let read = Arc::new(FakeTool::new("read", Effect::ReadWorkspace.into(), gate));
    let scripts = vec![script_round("look", json!([["read", "{}"]]))];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    harness.with_tools(vec![Arc::<FakeTool>::clone(&read)]);
    let (handle, _exit) = harness.start().await;
    enqueue(&handle, "look").await;
    let deadline = Instant::now() + WAIT;
    while read.invoked.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "the call never ran");
        sleep(Duration::from_millis(5)).await;
    }
    assert!(!harness.resources.all_released());
    harness.crash().await;
    harness.resources.released().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn standing_in_line_after_an_answer_costs_no_budget_and_starts_nothing() {
    let budget = Duration::from_millis(1500);
    let limits = config(|parts| {
        parts.turn = TurnConfig::try_new(TurnConfigParts {
            stop_drain_deadline: DRAIN,
            turn_active_budget: budget,
            ..TurnConfigParts::default()
        })
        .expect("turn config");
        parts.resource_wait_max = Duration::from_millis(200);
    });
    let (harness, handle, _exit, item, others) = Box::pin(approved_in_line(limits)).await;
    sleep(budget * 2).await;
    assert_eq!(started(&events(&handle).await), 1, "only the script itself");
    drop(others);
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
    let events = events(&handle).await;
    let end = finished(&events)[0];
    assert!(end.active_ms + 2 * 1500 <= end.wall_ms + 2, "{end:?}");
    let ended = events.iter().filter_map(|event| match event {
        SessionEvent::ToolCallCompleted(call) => Some(call.status),
        _ => None,
    });
    assert_eq!(ended.collect::<Vec<_>>(), [ToolStatus::Ok, ToolStatus::Ok]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_in_line_ends_the_turn_at_once_without_running_the_call() {
    let (harness, handle, _exit, item, others) = Box::pin(approved_in_line(config(|_| {}))).await;
    let since = Instant::now();
    stop(&handle, StopScope::RunningTurn).await;
    harness
        .wait_item(item, |state| state.kind() == StateKind::Stopped)
        .await;
    assert!(since.elapsed() < WAIT / 2);
    assert_eq!(started(&events(&handle).await), 1);
    drop(others);
    assert!(harness.resources.all_released());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shutdown_and_a_crash_in_line_interrupt_the_turn_and_hold_nothing() {
    for crash in [false, true] {
        let (mut harness, handle, exit, item, others) =
            Box::pin(approved_in_line(config(|_| {}))).await;
        if crash {
            harness.crash().await;
            drop(others);
            harness.resources.released().await;
        } else {
            timeout_shutdown(&handle).await;
            exit_of(exit).await.expect("clean exit");
            drop(others);
            assert!(harness.resources.all_released());
        }
        let (handle, _exit) = harness.start().await;
        let row = harness.item(item).await;
        assert_eq!(row.state().kind(), StateKind::Interrupted, "crash: {crash}");
        assert_eq!(started(&events(&handle).await), 1, "crash: {crash}");
        // The session works on.
        harness.provider.push(text_round("again"));
        let next = enqueue(&handle, "go on").await;
        let row = harness.wait_item(next, ItemState::is_terminal).await;
        assert_eq!(row.state(), &ItemState::Succeeded, "crash: {crash}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_denied_call_gets_the_permit_back_for_the_rest_of_the_turn() {
    let (harness, handle, _exit, item) = asking(config(|_| {})).await;
    let others = occupy(&harness).await;
    let mut live = subscribe(&handle, 0, None, DeltaMode::On).await;
    let approval = pending_approval(&handle).await;
    let mut deny = approve(approval, device());
    deny.decision = session::ApprovalDecision::Deny { reason: None };
    handle.respond_approval(deny).await.expect("denied");
    in_line(&mut live).await;
    assert_eq!(harness.provider.calls(), 1, "the model is not asked yet");
    drop(others);
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
}
