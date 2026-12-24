//! Plans through the actor: proposing, answering, and the turn that carries one out.
use crate::prelude::*;

use std::sync::Arc;

use agent::{ChatMessage, Effect};
use serde_json::json;
use session::{
    PlanAnswer, PlanChoice, PlanDecision, PlanProposed, SessionEvent,
    re_exports::{ItemId, Mode, PlanId, TurnId},
};
use tokio::{sync::Semaphore, time::timeout};
use work_queue::{
    Delivery, EnqueueCommand, ItemState, MessageContent, PlanNote, PlanStart, TurnMessage,
    TurnOverrides, TurnPayload,
};

use super::{
    branches::{try_submit, turn_lane, turn_of},
    children::tool,
    edits::stop_running,
    fixtures::{
        Act, Harness, Step, WAIT, config, device, enqueue, enqueue_command, events, hanging_round,
        idempotency_key, script_round, text_round, turn_command, wait_calls, wait_events,
    },
    retry::try_retry,
    steer::steer,
};
use crate::{ErrorKind, PlanResponded, RespondPlanRequest, SessionHandle};

pub(super) mod crash;
mod refused;
mod waiting;

pub(super) const BODY: &str = "1. Change the client.";

pub(super) fn planning_command() -> EnqueueCommand {
    let command = turn_command("plan the retry");
    let overrides = TurnOverrides {
        profile: None,
        mode: Some(Mode::Plan),
    };
    EnqueueCommand::new(
        command.lane().clone(),
        command.payload().clone(),
        overrides,
        Delivery::NextTurn,
    )
    .expect("planning command")
}

/// The rounds of a turn that proposes a plan.
pub(super) fn planning_rounds() -> Vec<Vec<Step>> {
    vec![
        script_round("plan", json!({"plan": BODY})),
        text_round("Here is the plan."),
    ]
}

pub(super) fn proposed(events: &[SessionEvent]) -> Vec<&PlanProposed> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::PlanProposed(plan) => Some(&**plan),
            _ => None,
        })
        .collect()
}

/// Runs a turn that proposes a plan.
pub(super) async fn plan_turn(harness: &Harness, handle: &SessionHandle) -> (TurnId, PlanId) {
    let item = enqueue_command(handle, planning_command()).await;
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
    let events = events(handle).await;
    let plan = proposed(&events).pop().expect("a plan").plan_id;
    (turn_of(&events, item).turn_id, plan)
}

/// A session whose first turn proposed a plan; `after` are the rounds that follow.
pub(super) async fn planned(after: Vec<Vec<Step>>) -> (Harness, SessionHandle, TurnId, PlanId) {
    let mut rounds = planning_rounds();
    rounds.extend(after);
    let mut harness = Harness::new(rounds, config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let (turn, plan) = plan_turn(&harness, &handle).await;
    (harness, handle, turn, plan)
}

fn accepting(start: PlanStart, note: Option<&str>) -> PlanChoice {
    PlanChoice::Accept {
        start,
        note: note.map(|note| PlanNote::new(note).expect("a note")),
    }
}

fn request(plan: PlanId, expected_leaf: TurnId, choice: PlanChoice) -> RespondPlanRequest {
    RespondPlanRequest {
        answer: PlanAnswer {
            plan,
            expected_leaf,
            choice,
        },
        by: device(),
        key: idempotency_key(),
    }
}

async fn respond(
    handle: &SessionHandle,
    request: RespondPlanRequest,
) -> Result<PlanResponded, Error> {
    timeout(WAIT, handle.respond_plan(request))
        .await
        .expect("answer in time")
}

/// Accepts a plan and returns the item that carries it out.
pub(super) async fn accept(
    handle: &SessionHandle,
    plan: PlanId,
    leaf: TurnId,
    start: PlanStart,
) -> ItemId {
    let answered = respond(handle, request(plan, leaf, accepting(start, None))).await;
    let PlanDecision::Accepted { item, .. } = answered.expect("accepted").decision else {
        panic!("the plan was accepted");
    };
    item
}

/// The first request sent after `calls` earlier ones, as its user messages.
fn users(harness: &Harness, calls: usize) -> Vec<String> {
    let requests = harness.provider.requests.lock().expect("lock");
    let texts = requests[calls].messages().iter();
    let texts = texts.filter_map(|message| match message {
        ChatMessage::User { text } => Some(text.clone()),
        _ => None,
    });
    texts.collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_accepted_plan_is_carried_out_after_the_conversation() {
    let (harness, handle, leaf, plan) = planned(vec![text_round("done")]).await;
    let answer = request(plan, leaf, accepting(PlanStart::Continue, Some("be quick")));
    let answered = respond(&handle, answer.clone()).await.expect("accepted");
    let PlanDecision::Accepted { item, start } = answered.decision else {
        panic!("the plan was accepted");
    };
    assert_eq!((start, answered.replayed), (PlanStart::Continue, false));
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);

    let events = events(&handle).await;
    let started = turn_of(&events, item);
    assert_eq!(started.parent_turn_id, Some(leaf));
    assert_eq!((started.plan_id, started.mode), (Some(plan), Mode::Agent));
    let users = users(&harness, 2);
    assert_eq!(users.len(), 2, "the planning turn is read too");
    assert!(users[1].contains("the user accepted the plan below"));
    assert!(users[1].contains(BODY));
    assert!(users[1].ends_with("\n\nbe quick"));

    // A repeat of the same request gets the same answer, however late.
    let again = respond(&handle, answer).await.expect("replayed");
    assert_eq!((again.decision, again.replayed), (answered.decision, true));
    let decisions = events
        .iter()
        .filter(|event| matches!(event, SessionEvent::PlanDecided(_)));
    assert_eq!(decisions.count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fresh_start_reads_the_plan_alone_and_is_repeated_as_such() {
    let (harness, handle, leaf, plan) = planned(vec![text_round("done")]).await;
    let item = accept(&handle, plan, leaf, PlanStart::Fresh).await;
    harness.wait_item(item, ItemState::is_terminal).await;
    let users_of = |calls| users(&harness, calls);
    let first = users_of(2);
    assert_eq!(first.len(), 1);
    assert!(first[0].starts_with("[The plan the user accepted]"));
    assert!(first[0].contains(BODY) && first[0].contains("recall(id)"));
    assert!(first[0].contains("the user accepted the plan above"));
    assert!(!first[0].contains("plan the retry"));

    let turn = turn_of(&events(&handle).await, item);
    let again = turn_lane(TurnPayload::Regenerate { turn: turn.turn_id });
    let again = try_submit(&handle, again).await.expect("regenerate");
    harness.wait_item(again, ItemState::is_terminal).await;
    assert_eq!(users_of(3), first);
    let again = turn_of(&events(&handle).await, again);
    assert_eq!((again.plan_id, again.start), (Some(plan), turn.start));

    // The discussion is still there for a message from the planning turn.
    let back = turn_lane(TurnPayload::SetActiveBranch { leaf });
    let back = try_submit(&handle, back).await.expect("switch");
    harness.wait_item(back, ItemState::is_terminal).await;
    let talk = enqueue(&handle, "why?").await;
    harness.wait_item(talk, ItemState::is_terminal).await;
    let talk = users_of(4);
    assert!(talk[0].contains("plan the retry") && talk[1].ends_with("why?"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_start_is_retried_as_accepted() {
    let failing = vec![Step::Fail(agent::ErrorKind::InvalidRequest, "no")];
    let after = vec![failing, text_round("done")];
    let (harness, handle, leaf, plan) = planned(after).await;
    let item = accept(&handle, plan, leaf, PlanStart::Fresh).await;
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert!(matches!(row.state(), ItemState::Failed { .. }));
    let retried = try_retry(&handle, item).await.expect("retry").item.id();
    let row = harness.wait_item(retried, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
    let events = events(&handle).await;
    let (old, new) = (turn_of(&events, item), turn_of(&events, retried));
    assert_eq!((new.plan_id, new.start), (old.plan_id, old.start));
    assert_eq!(new.mode, Mode::Agent);
    assert_eq!(users(&harness, 3), users(&harness, 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_work_turn_can_be_sent_again_without_a_message() {
    let (harness, handle, leaf, plan) = planned(vec![text_round("done")]).await;
    let item = accept(&handle, plan, leaf, PlanStart::Continue).await;
    harness.wait_item(item, ItemState::is_terminal).await;
    let turn = turn_of(&events(&handle).await, item).turn_id;
    let inline = MessageContent::inline("").expect("inline");
    let message = TurnMessage::new(inline, Vec::new()).expect("a message");
    let edit = turn_lane(TurnPayload::EditAndResend { turn, message });
    let again = try_submit(&handle, edit).await.expect("edit");
    let row = harness.wait_item(again, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
    let turn = turn_of(&events(&handle).await, again);
    assert_eq!(turn.plan_id, Some(plan));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_outlives_a_stop_after_its_script() {
    let rounds = vec![
        script_round("plan", json!({"plan": BODY})),
        hanging_round(&["Here"]),
        text_round("done"),
    ];
    let mut harness = Harness::new(rounds, config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let item = enqueue_command(&handle, planning_command()).await;
    wait_calls(&harness.provider, 2).await;
    stop_running(&handle).await;
    harness.wait_item(item, ItemState::is_terminal).await;
    let events = wait_events(&handle, |events| !proposed(events).is_empty()).await;
    let plan = proposed(&events)[0].plan_id;
    let leaf = turn_of(&events, item).turn_id;
    let work = accept(&handle, plan, leaf, PlanStart::Continue).await;
    let row = harness.wait_item(work, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_script_leaves_no_plan() {
    let rounds = vec![
        script_round("plan", json!({"plan": BODY, "fail": true})),
        text_round("Sorry."),
    ];
    let mut harness = Harness::new(rounds, config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let item = enqueue_command(&handle, planning_command()).await;
    harness.wait_item(item, ItemState::is_terminal).await;
    assert!(proposed(&events(&handle).await).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_or_a_steer_during_the_script_drops_its_plan() {
    for stopped in [true, false] {
        let slow = json!({"plan": BODY, "calls": [["slow", "{}"]]});
        let rounds = vec![script_round("plan", slow), text_round("ok")];
        let mut harness = Harness::new(rounds, config(|_| {})).await;
        let gate = Arc::new(Semaphore::new(0));
        let act = Act::Gate(Arc::clone(&gate));
        harness.with_tools(vec![tool("slow", Effect::ReadWorkspace, act)]);
        let (handle, _exit) = harness.start().await;
        let item = enqueue_command(&handle, planning_command()).await;
        wait_events(&handle, |events| {
            let started = |event: &&SessionEvent| matches!(event, SessionEvent::ToolCallStarted(_));
            events.iter().filter(started).count() == 2
        })
        .await;
        if stopped {
            stop_running(&handle).await;
        } else {
            steer(&handle, "wait").await;
        }
        gate.add_permits(1);
        harness.wait_item(item, ItemState::is_terminal).await;
        assert!(proposed(&events(&handle).await).is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn of_two_answers_at_once_one_wins() {
    let (harness, handle, leaf, plan) = planned(vec![text_round("done")]).await;
    let held = Arc::clone(&harness.resources.session_active)
        .acquire_many_owned(4)
        .await
        .expect("open");
    let accept = respond(
        &handle,
        request(plan, leaf, accepting(PlanStart::Fresh, None)),
    );
    let go_here = respond(
        &handle,
        request(plan, leaf, accepting(PlanStart::Continue, None)),
    );
    let (one, two) = tokio::join!(accept, go_here);
    assert!(one.is_ok() != two.is_ok());
    let refused = one.err().or(two.err()).expect("one is refused");
    assert!(matches!(refused.kind(), ErrorKind::PlanRefused { .. }));
    // A message sent now waits behind the work and does not undo it.
    let talk = enqueue(&handle, "and then").await;
    drop(held);
    harness.wait_item(talk, ItemState::is_terminal).await;
    let started = events(&handle).await;
    let turns = started.iter().filter_map(|event| match event {
        SessionEvent::TurnStarted(turn) => Some((turn.plan_id, turn.mode)),
        _ => None,
    });
    let expected = [
        (None, Mode::Plan),
        (Some(plan), Mode::Agent),
        (None, Mode::Agent),
    ];
    assert_eq!(turns.collect::<Vec<_>>(), expected);
}
