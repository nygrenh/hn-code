//! Plans in the attention feed: when one is ready, and what ends that.
use crate::prelude::*;

use id_base::PlanId;
use session_runtime::WaitingPlan;

use super::*;

fn waiting_plan(byte: u8) -> WaitingPlan {
    WaitingPlan {
        plan_id: PlanId::from_bytes([byte; 16]),
        title: "Add retry".to_owned(),
    }
}

fn with_plan(
    seen: Seen,
    status: SessionStatus,
    turn: Option<&TurnEndNotice>,
    plan: Option<&WaitingPlan>,
) -> Transition {
    let notices = Notices {
        last_turn: turn,
        last_approval: None,
        oldest_pending: None,
        waiting_plan: plan,
        open_choice: None,
    };
    transition(seen, status, notices, now()).expect("transition")
}

/// The state after a planning turn ended and its plan waits.
fn ready(plan: &WaitingPlan, turn: &TurnEndNotice) -> Transition {
    with_plan(
        Seen::fresh(SessionStatus::Running),
        SessionStatus::Idle,
        Some(turn),
        Some(plan),
    )
}

#[test]
fn a_plan_is_ready_once_the_session_rests_and_wins_over_the_turn_end() {
    let (plan, turn) = (waiting_plan(1), turn_end(TurnEnd::Completed));
    let fresh = Seen::fresh(SessionStatus::Running);
    for busy in [SessionStatus::Running, SessionStatus::Queued] {
        let change = with_plan(fresh, busy, None, Some(&plan));
        assert_eq!(change.change, AttentionChange::Keep);
    }
    let change = ready(&plan, &turn);
    assert_eq!(
        stored(&change, 1).kind,
        AttentionKind::PlanReady {
            plan_id: plan.plan_id,
            turn_id: Some(turn.turn_id),
            title: "Add retry".to_owned(),
        }
    );
    let again = with_plan(change.seen, SessionStatus::Idle, Some(&turn), Some(&plan));
    assert_eq!(again.change, AttentionChange::Keep, "announced once");
    assert_eq!(again.resolved.plan, None);
}

#[test]
fn a_waiting_plan_stays_through_a_question_and_names_the_new_turn() {
    let (plan, turn) = (waiting_plan(1), turn_end(TurnEnd::Completed));
    let shown = ready(&plan, &turn);
    let asked = with_plan(shown.seen, SessionStatus::Running, Some(&turn), Some(&plan));
    assert_eq!(asked.change, AttentionChange::Keep);
    let answer = turn_end(TurnEnd::Completed);
    let answered = with_plan(asked.seen, SessionStatus::Idle, Some(&answer), Some(&plan));
    assert!(matches!(
        stored(&answered, 2).kind,
        AttentionKind::PlanReady { turn_id, .. } if turn_id == Some(answer.turn_id)
    ));
}

#[test]
fn a_decision_or_a_new_version_clears_it_once() {
    let (plan, turn) = (waiting_plan(1), turn_end(TurnEnd::Completed));
    let shown = ready(&plan, &turn);
    let next = waiting_plan(2);
    for (status, waiting) in [
        (SessionStatus::Idle, None),
        (SessionStatus::Queued, None),
        (SessionStatus::Running, Some(&next)),
    ] {
        let cleared = with_plan(shown.seen, status, Some(&turn), waiting);
        let item = stored(&cleared, 2);
        assert_eq!((item.kind, item.resolved), (AttentionKind::None, None));
        assert_eq!(cleared.resolved.plan, Some(plan.plan_id));
        let after = with_plan(cleared.seen, status, Some(&turn), waiting);
        assert_eq!(after.change, AttentionChange::Keep);
        assert_eq!(after.resolved.plan, None);
    }
    // The update that clears it can be the one that shows the next.
    let replaced = with_plan(shown.seen, SessionStatus::Idle, Some(&turn), Some(&next));
    assert_eq!(replaced.resolved.plan, Some(plan.plan_id));
    assert!(matches!(
        stored(&replaced, 2).kind,
        AttentionKind::PlanReady { plan_id, .. } if plan_id == next.plan_id
    ));
}

#[test]
fn an_approval_comes_before_the_plan_which_returns_after_the_turn() {
    let (plan, turn) = (waiting_plan(1), turn_end(TurnEnd::Completed));
    let shown = ready(&plan, &turn);
    let approval = approval();
    let request = requested(approval, "{}");
    let notices = Notices {
        last_turn: Some(&turn),
        last_approval: None,
        oldest_pending: Some(&request),
        waiting_plan: Some(&plan),
        open_choice: None,
    };
    let asked = transition(shown.seen, waiting(approval, 1), notices, now()).expect("transition");
    let kind = stored(&asked, 2).kind;
    assert!(matches!(kind, AttentionKind::AwaitingApproval { .. }));
    assert_eq!(asked.resolved.plan, None, "it still waits");
    let end = turn_end(TurnEnd::Completed);
    let back = with_plan(asked.seen, SessionStatus::Idle, Some(&end), Some(&plan));
    assert!(matches!(
        stored(&back, 3).kind,
        AttentionKind::PlanReady { .. }
    ));
}
