//! The waiting plan in the index updates: what the session list shows.
use crate::prelude::*;

use session::{PlanChoice, re_exports::PlanStart};
use work_queue::{ItemState, TurnPayload};

use super::{
    super::{
        branches::{try_submit, turn_lane, turn_of},
        edits::stop_running,
        fixtures::{
            Harness, enqueue, enqueue_command, events, hanging_round, script_round, text_round,
            wait_calls,
        },
    },
    BODY, accept, planned, planning_command, proposed, request, respond,
};
use crate::{SessionHandle, WaitingPlan};

fn waiting(handle: &SessionHandle) -> Option<WaitingPlan> {
    handle.index_updates().current().waiting_plan
}

/// The plan that waits, which the index and the live status must agree on.
fn waiting_id(handle: &SessionHandle) -> Option<session::re_exports::PlanId> {
    let plan = waiting(handle).map(|plan| plan.plan_id);
    assert_eq!(handle.status().current().waiting_plan, plan);
    plan
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_waits_until_it_is_rejected_and_survives_a_reopen() {
    let (mut harness, handle, leaf, plan) = planned(Vec::new()).await;
    let shown = waiting(&handle).expect("a plan waits");
    assert_eq!((shown.plan_id, shown.title.is_empty()), (plan, false));

    harness.crash().await;
    let (handle, _exit) = harness.start().await;
    assert_eq!(waiting(&handle), Some(shown));
    let answered = respond(&handle, request(plan, leaf, PlanChoice::Reject)).await;
    answered.expect("rejected");
    assert_eq!(waiting(&handle), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn accepting_replacing_and_leaving_the_branch_end_the_wait() {
    let after = vec![
        hanging_round(&["working"]),
        script_round("second", serde_json::json!({"plan": BODY})),
        text_round("a second one"),
    ];
    let (harness, handle, leaf, first) = planned(after).await;
    let work = accept(&handle, first, leaf, PlanStart::Continue).await;
    assert_eq!(waiting_id(&handle), None);
    wait_calls(&harness.provider, 3).await;
    stop_running(&handle).await;
    harness.wait_item(work, ItemState::is_terminal).await;
    assert_eq!(waiting_id(&handle), None, "a turn carried it out");

    // Back at the planning turn, the plan waits again; a new version takes its place.
    let back = turn_lane(TurnPayload::SetActiveBranch { leaf });
    let back = try_submit(&handle, back).await.expect("switch");
    harness.wait_item(back, ItemState::is_terminal).await;
    assert_eq!(waiting_id(&handle), Some(first));
    let again = enqueue_command(&handle, planning_command()).await;
    harness.wait_item(again, ItemState::is_terminal).await;
    let log = events(&handle).await;
    let second = proposed(&log).pop().expect("a second plan").plan_id;
    assert_eq!(waiting_id(&handle), Some(second));

    let done = turn_of(&log, work).turn_id;
    let away = turn_lane(TurnPayload::SetActiveBranch { leaf: done });
    let away = try_submit(&handle, away).await.expect("switch");
    harness.wait_item(away, ItemState::is_terminal).await;
    assert_eq!(waiting_id(&handle), None, "off this branch");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_does_not_end_the_wait() {
    let (harness, handle, _leaf, plan) = planned(vec![text_round("because")]).await;
    let talk = enqueue(&handle, "why?").await;
    harness.wait_item(talk, ItemState::is_terminal).await;
    assert_eq!(waiting_id(&handle), Some(plan));
}
