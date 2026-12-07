//! Every state against every transition.

use hn_code_work_queue::{
    Actor, Delivery, Effects, EndedBy, ErrorKind, FailureClass, FailureMessage, InterruptReason,
    ItemState, Lane, StateKind, Transition, TransitionKind, WorkItem, WorkItemParts,
};

use crate::fixtures::{at, expect_err, parts, turn, turn_payload};

const LEGAL: &[(StateKind, TransitionKind, StateKind)] = &[
    (StateKind::Queued, TransitionKind::Claim, StateKind::Running),
    (
        StateKind::Queued,
        TransitionKind::Cancel,
        StateKind::Cancelled,
    ),
    (
        StateKind::Queued,
        TransitionKind::Deliver,
        StateKind::Delivered,
    ),
    (
        StateKind::Running,
        TransitionKind::Succeed,
        StateKind::Succeeded,
    ),
    (StateKind::Running, TransitionKind::Fail, StateKind::Failed),
    (
        StateKind::Running,
        TransitionKind::RequestStop,
        StateKind::Stopping,
    ),
    (
        StateKind::Running,
        TransitionKind::Interrupt,
        StateKind::Interrupted,
    ),
    (
        StateKind::Stopping,
        TransitionKind::Stop,
        StateKind::Stopped,
    ),
    (
        StateKind::Stopping,
        TransitionKind::Succeed,
        StateKind::Succeeded,
    ),
    (StateKind::Stopping, TransitionKind::Fail, StateKind::Failed),
    (
        StateKind::Stopping,
        TransitionKind::Interrupt,
        StateKind::Interrupted,
    ),
];

fn ended_by() -> EndedBy {
    EndedBy {
        actor: Actor::Master,
        stop_item: None,
    }
}

fn state_of(kind: StateKind) -> ItemState {
    match kind {
        StateKind::Queued => ItemState::Queued,
        StateKind::Running => ItemState::Running,
        StateKind::Stopping => ItemState::Stopping,
        StateKind::Succeeded => ItemState::Succeeded,
        StateKind::Failed => ItemState::Failed {
            class: FailureClass::Internal,
            message: None,
        },
        StateKind::Stopped => ItemState::Stopped { by: ended_by() },
        StateKind::Interrupted => ItemState::Interrupted {
            effects: Effects::None,
            reason: InterruptReason::Crash,
        },
        StateKind::Cancelled => ItemState::Cancelled { by: ended_by() },
        StateKind::Delivered => ItemState::Delivered { turn: turn(1) },
    }
}

fn transition_of(kind: TransitionKind) -> Transition {
    match kind {
        TransitionKind::Claim => Transition::Claim,
        TransitionKind::Deliver => Transition::Deliver { turn: turn(1) },
        TransitionKind::Cancel => Transition::Cancel { by: ended_by() },
        TransitionKind::RequestStop => Transition::RequestStop,
        TransitionKind::Succeed => Transition::Succeed,
        TransitionKind::Fail => Transition::Fail {
            class: FailureClass::Internal,
            message: None,
        },
        TransitionKind::Stop => Transition::Stop { by: ended_by() },
        TransitionKind::Interrupt => Transition::Interrupt {
            effects: Effects::Possible,
            reason: InterruptReason::Crash,
        },
    }
}

#[test]
fn every_legal_transition_reaches_its_target_state() {
    for (from, transition, to) in LEGAL {
        let next = state_of(*from).apply(&transition_of(*transition)).unwrap();
        assert_eq!(next.kind(), *to, "{from} {transition}");
    }
}

#[test]
fn every_other_state_transition_pair_is_rejected() {
    let mut rejected = 0;
    for from in StateKind::ALL {
        for transition in TransitionKind::ALL {
            if LEGAL.iter().any(|(f, t, _)| f == from && t == transition) {
                continue;
            }
            let kind = expect_err(state_of(*from).apply(&transition_of(*transition)));
            assert_eq!(
                kind,
                ErrorKind::InvalidTransition {
                    from: *from,
                    transition: *transition
                }
            );
            rejected += 1;
        }
    }
    assert_eq!(
        rejected,
        StateKind::ALL.len() * TransitionKind::ALL.len() - LEGAL.len()
    );
}

#[test]
fn terminal_states_are_exactly_those_with_no_legal_transition() {
    for state in StateKind::ALL {
        let has_exit = LEGAL.iter().any(|(from, _, _)| from == state);
        assert_eq!(state_of(*state).is_terminal(), !has_exit, "{state}");
    }
}

#[test]
fn state_storage_text_is_frozen_and_has_no_unknown_state() {
    assert!("unknown".parse::<StateKind>().is_err());
    let names: Vec<_> = StateKind::ALL.iter().map(|state| state.as_str()).collect();
    assert_eq!(
        names,
        [
            "queued",
            "running",
            "stopping",
            "succeeded",
            "failed",
            "stopped",
            "interrupted",
            "cancelled",
            "delivered"
        ]
    );
}

fn queued() -> WorkItem {
    WorkItem::try_from(parts(1, Lane::Turn, turn_payload("x"), 1)).unwrap()
}

#[test]
fn deliver_of_a_non_steer_item_is_rejected_even_from_queued() {
    let kind = expect_err(queued().transitioned(&Transition::Deliver { turn: turn(1) }, at(5)));
    assert_eq!(
        kind,
        ErrorKind::InvalidTransition {
            from: StateKind::Queued,
            transition: TransitionKind::Deliver
        }
    );
}

#[test]
fn claim_sets_claim_time_advances_revision_and_clears_steer() {
    let mut row: WorkItemParts = queued().into();
    row.delivery = Delivery::Steer;
    let item = WorkItem::try_from(row).unwrap();
    let claimed = item.transitioned(&Transition::Claim, at(5)).unwrap();
    assert_eq!(claimed.claimed_at(), Some(at(5)));
    assert_eq!(claimed.delivery(), Delivery::NextTurn);
    assert_eq!(claimed.revision().get(), item.revision().get() + 1);
}

#[test]
fn request_stop_sets_cancel_time_and_terminal_sets_finish_time() {
    let running = queued().transitioned(&Transition::Claim, at(5)).unwrap();
    let stopping = running
        .transitioned(&Transition::RequestStop, at(6))
        .unwrap();
    assert_eq!(stopping.cancel_requested_at(), Some(at(6)));
    assert_eq!(stopping.finished_at(), None);
    let stopped = stopping
        .transitioned(&Transition::Stop { by: ended_by() }, at(7))
        .unwrap();
    assert_eq!(stopped.finished_at(), Some(at(7)));
}

#[test]
fn failure_message_truncates_at_a_character_boundary() {
    let message = FailureMessage::truncated(&"é".repeat(1000));
    assert_eq!(message.as_str().len(), 1024);
    assert!(message.as_str().chars().all(|c| c == 'é'));
}
