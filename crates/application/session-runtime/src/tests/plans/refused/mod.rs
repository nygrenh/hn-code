//! Answers that are refused, and starts whose conversation changed.
use crate::prelude::*;

use session::{
    PlanChoice, SessionEvent,
    re_exports::{Actor, DeviceId, PlanId, TurnId},
};
use work_queue::{
    CarryOutPlan, EditCommand, FailureClass, ItemState, MessageContent, MoveTo, PlanStart,
    TurnMessage, TurnPayload,
};

use super::{
    super::{
        archive::archive,
        branches::{try_submit, turn_lane, turn_of},
        edits::edit,
        fixtures::{Harness, SLOTS, enqueue, events, hanging_round, text_round, wait_calls},
    },
    BODY, accept, accepting, plan_turn, planned, planning_rounds, proposed, request, respond,
};
use crate::{ErrorKind, PlanOutcome, PlanRefusal, RuntimeEntity, SessionHandle};

async fn refusal(
    handle: &SessionHandle,
    plan: PlanId,
    leaf: TurnId,
    choice: PlanChoice,
) -> ErrorKind {
    let answered = respond(handle, request(plan, leaf, choice)).await;
    answered.expect_err("refused").kind()
}

const fn refused(reason: PlanRefusal) -> ErrorKind {
    ErrorKind::PlanRefused { reason }
}

fn go() -> PlanChoice {
    accepting(PlanStart::Continue, None)
}

/// Keeps every turn from starting until the permits are dropped.
async fn hold(harness: &Harness) -> tokio::sync::OwnedSemaphorePermit {
    let permits = u32::try_from(SLOTS).expect("a few");
    std::sync::Arc::clone(&harness.resources.session_active)
        .acquire_many_owned(permits)
        .await
        .expect("open")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_answer_learns_the_first_one() {
    let (harness, handle, leaf, plan) = planned(vec![text_round("done")]).await;
    let other = Actor::Device(DeviceId::from_bytes([8; 32]));
    let held = hold(&harness).await;
    let mut first = request(plan, leaf, go());
    first.by = other;
    respond(&handle, first.clone()).await.expect("accepted");
    let decided = refused(PlanRefusal::Decided {
        outcome: PlanOutcome::Accepted,
        by: Some(other),
    });
    // While the work waits for a permit, and after it ended.
    for choice in [go(), PlanChoice::Reject] {
        assert_eq!(refusal(&handle, plan, leaf, choice).await, decided);
    }
    let mut reused = first;
    reused.answer.choice = PlanChoice::Reject;
    let reused = respond(&handle, reused).await.expect_err("another answer");
    assert_eq!(reused.kind(), ErrorKind::IdempotencyConflict);
    drop(held);
    let item = events_item(&handle).await;
    harness.wait_item(item, ItemState::is_terminal).await;
    for choice in [go(), PlanChoice::Reject] {
        assert_eq!(refusal(&handle, plan, leaf, choice).await, decided);
    }
}

/// The item the last decision queued.
async fn events_item(handle: &SessionHandle) -> session::re_exports::ItemId {
    let events = events(handle).await;
    let item = events.iter().rev().find_map(|event| match event {
        SessionEvent::PlanDecided(decided) => match decided.decision {
            session::PlanDecision::Accepted { item, .. } => Some(item),
            session::PlanDecision::Rejected => None,
        },
        _ => None,
    });
    item.expect("an accepted plan")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rejected_plan_can_only_be_accepted() {
    let (harness, handle, leaf, plan) = planned(vec![text_round("done")]).await;
    let rejecting = request(plan, leaf, PlanChoice::Reject);
    let rejected = respond(&handle, rejecting.clone()).await.expect("rejected");
    assert_eq!(rejected.decision, session::PlanDecision::Rejected);
    let again = respond(&handle, rejecting).await.expect("replayed");
    assert!(again.replayed);
    let decided = refused(PlanRefusal::Decided {
        outcome: PlanOutcome::Rejected,
        by: Some(super::super::fixtures::device()),
    });
    assert_eq!(
        refusal(&handle, plan, leaf, PlanChoice::Reject).await,
        decided
    );
    let item = accept(&handle, plan, leaf, PlanStart::Continue).await;
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_needs_the_newest_plan_at_the_leaf_of_an_idle_session() {
    let mut rounds = planning_rounds();
    rounds.extend([text_round("talk"), hanging_round(&["busy"])]);
    let (harness, handle, first, old) = planned(rounds).await;
    let unknown = PlanId::from_bytes([9; 16]);
    let missing = ErrorKind::NotFound {
        entity: RuntimeEntity::Plan,
    };
    assert_eq!(refusal(&handle, unknown, first, go()).await, missing);

    let (second, plan) = plan_turn(&harness, &handle).await;
    let superseded = refused(PlanRefusal::Superseded);
    assert_eq!(refusal(&handle, old, second, go()).await, superseded);

    let talk = enqueue(&handle, "one question").await;
    harness.wait_item(talk, ItemState::is_terminal).await;
    let moved = refused(PlanRefusal::LeafMoved);
    assert_eq!(refusal(&handle, plan, second, go()).await, moved);
    let leaf = turn_of(&events(&handle).await, talk).turn_id;

    let held = hold(&harness).await;
    enqueue(&handle, "waits").await;
    let waiting = refused(PlanRefusal::LaneNotEmpty);
    assert_eq!(refusal(&handle, plan, leaf, go()).await, waiting);
    drop(held);
    wait_calls(&harness.provider, 6).await;
    let running = refused(PlanRefusal::TurnRunning);
    assert_eq!(refusal(&handle, plan, leaf, go()).await, running);
    assert_eq!(
        refusal(&handle, plan, leaf, PlanChoice::Reject).await,
        running
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_archived_session_takes_no_answer() {
    let (_harness, handle, leaf, plan) = planned(Vec::new()).await;
    archive(&handle).await.expect("archive");
    assert_eq!(
        refusal(&handle, plan, leaf, go()).await,
        ErrorKind::Archived
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_whose_conversation_changed_fails_and_the_plan_opens_again() {
    let mut rounds = vec![text_round("hello")];
    rounds.extend(planning_rounds());
    rounds.push(text_round("done"));
    let mut harness = Harness::new(rounds, super::super::fixtures::config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let talk = enqueue(&handle, "hi").await;
    harness.wait_item(talk, ItemState::is_terminal).await;
    let earlier = turn_of(&events(&handle).await, talk).turn_id;
    let (leaf, plan) = plan_turn(&harness, &handle).await;

    let held = hold(&harness).await;
    let work = accept(&handle, plan, leaf, PlanStart::Continue).await;
    let switch = |leaf| turn_lane(TurnPayload::SetActiveBranch { leaf });
    let switched = try_submit(&handle, switch(earlier)).await.expect("switch");
    let expected = harness.item(switched).await.revision();
    edit(
        &handle,
        EditCommand::Move {
            item: switched,
            expected,
            to: MoveTo::Head,
        },
    )
    .await;
    harness.wait_item(switched, ItemState::is_terminal).await;
    drop(held);
    let row = harness.wait_item(work, ItemState::is_terminal).await;
    let ItemState::Failed { class, message, .. } = row.state() else {
        panic!("the start failed, got {:?}", row.state());
    };
    assert_eq!(*class, FailureClass::Rejected);
    assert_eq!(
        message.as_ref().expect("a reason").as_str(),
        "The conversation changed before the work started. Accept the plan again."
    );

    let back = try_submit(&handle, switch(leaf)).await.expect("switch");
    harness.wait_item(back, ItemState::is_terminal).await;
    let work = accept(&handle, plan, leaf, PlanStart::Continue).await;
    let row = harness.wait_item(work, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
}

#[tokio::test(flavor = "multi_thread")]
async fn work_on_a_plan_and_empty_messages_cannot_be_enqueued() {
    let (_harness, handle, leaf, plan) = planned(Vec::new()).await;
    let work = TurnPayload::CarryOutPlan(CarryOutPlan {
        plan,
        leaf,
        start: PlanStart::Continue,
        note: None,
    });
    let error = try_submit(&handle, turn_lane(work))
        .await
        .expect_err("refused");
    assert_eq!(error.kind(), ErrorKind::InvalidRequest { field: "payload" });
    let message = || {
        let inline = MessageContent::inline("").expect("inline");
        TurnMessage::new(inline, Vec::new()).expect("a message")
    };
    let empty = ErrorKind::InvalidRequest { field: "message" };
    for payload in [
        TurnPayload::Turn(message()),
        TurnPayload::EditAndResend {
            turn: leaf,
            message: message(),
        },
    ] {
        let error = try_submit(&handle, turn_lane(payload)).await;
        assert_eq!(error.expect_err("refused").kind(), empty);
    }
    let events = events(&handle).await;
    assert_eq!(proposed(&events)[0].draft.body(), BODY);
}
