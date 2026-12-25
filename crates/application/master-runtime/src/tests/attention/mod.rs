//! Attention transitions (S4 R-08): approval requests and resolutions from the actor's
//! notices, turn ends, coalesced updates, and the persisted detail read back.
use crate::prelude::*;

use catalog::{
    ApprovalOutcome, AttentionChange, AttentionEntry, AttentionRecord, AttentionState, ChangeSeq,
    SessionStatus,
};
use id_base::{ApprovalId, DeviceId, ItemId, ProjectId, SessionId, ToolCallId, TurnId};
use session::TurnEnd;
use session_runtime::{ApprovalNotice, TurnEndNotice};
use time_base::Timestamp;
use work_queue::{Effects, FailureClass, InterruptReason};

use crate::{
    AttentionItem, AttentionKind,
    attention::{Notices, Seen, Transition, transition},
};

mod choices;
mod plans;

fn approval() -> ApprovalId {
    ApprovalId::random().expect("entropy")
}

fn requested(approval_id: ApprovalId, preview: &str) -> ApprovalNotice {
    ApprovalNotice::Requested {
        approval_id,
        turn_id: TurnId::random().expect("entropy"),
        tool_call_id: ToolCallId::random().expect("entropy"),
        tool_name: "run_command".to_owned(),
        args_preview: preview.to_owned(),
    }
}

fn resolved(approval_id: ApprovalId, by: work_queue::Actor) -> ApprovalNotice {
    ApprovalNotice::Resolved {
        approval_id,
        outcome: session_runtime::re_exports::ApprovalOutcome::Approved,
        by,
    }
}

fn turn_end(end: TurnEnd) -> TurnEndNotice {
    TurnEndNotice {
        turn_id: TurnId::random().expect("entropy"),
        item_id: ItemId::random().expect("entropy"),
        end,
    }
}

fn now() -> Timestamp {
    Timestamp::now().expect("clock")
}

fn step(
    seen: Seen,
    status: SessionStatus,
    turn: Option<&TurnEndNotice>,
    notice: Option<&ApprovalNotice>,
) -> Transition {
    transition(
        seen,
        status,
        Notices {
            last_turn: turn,
            last_approval: notice,
            oldest_pending: notice
                .filter(|notice| matches!(notice, ApprovalNotice::Requested { .. })),
            waiting_plan: None,
            open_choice: None,
        },
        now(),
    )
    .expect("transition")
}

/// Stores the transition as the catalog would and reads it back as a feed entry.
fn stored(change: &Transition, seq: u64) -> AttentionItem {
    let AttentionChange::Set { state, at, detail } = change.change.clone() else {
        panic!("expected a transition, got {:?}", change.change);
    };
    AttentionItem::from_entry(AttentionEntry {
        session_id: SessionId::random().expect("entropy"),
        project_id: ProjectId::random().expect("entropy"),
        record: AttentionRecord {
            state,
            at,
            seq: ChangeSeq::try_from(seq).expect("seq"),
            detail,
        },
        resolved: change.resolved.approval,
    })
    .expect("readable detail")
}

#[test]
fn a_new_request_is_an_awaiting_transition_with_its_tool_and_a_bounded_preview() {
    let approval = approval();
    let long = "é".repeat(400);
    let change = step(
        Seen::fresh(SessionStatus::Running),
        SessionStatus::AwaitingApproval(approval, std::num::NonZeroU32::MIN),
        None,
        Some(&requested(approval, &long)),
    );
    let item = stored(&change, 3);
    let AttentionKind::AwaitingApproval {
        approval_id,
        count,
        tool,
        args_preview,
    } = item.kind
    else {
        panic!("expected awaiting_approval, got {:?}", item.kind);
    };
    assert_eq!(approval_id, approval);
    assert_eq!(tool, "run_command");
    assert_eq!(count, 1);
    assert!(args_preview.len() <= 512 && long.starts_with(&args_preview));
    assert_eq!(item.resolved, None);

    let again = step(
        change.seen,
        SessionStatus::AwaitingApproval(approval, std::num::NonZeroU32::MIN),
        None,
        Some(&requested(approval, &long)),
    );
    assert_eq!(
        again.change,
        AttentionChange::Keep,
        "a request is announced once"
    );
}

#[test]
fn a_request_that_disagrees_with_the_status_is_not_announced() {
    let change = step(
        Seen::fresh(SessionStatus::Running),
        SessionStatus::Running,
        None,
        Some(&requested(approval(), "{}")),
    );
    assert_eq!(change.change, AttentionChange::Keep);
}

#[test]
fn a_resolution_clears_attention_and_carries_who_resolved_it() {
    let approval = approval();
    let pending = step(
        Seen::fresh(SessionStatus::Running),
        SessionStatus::AwaitingApproval(approval, std::num::NonZeroU32::MIN),
        None,
        Some(&requested(approval, "{}")),
    );
    let device = DeviceId::from_bytes([7; 32]);
    let change = step(
        pending.seen,
        SessionStatus::Running,
        None,
        Some(&resolved(approval, work_queue::Actor::Device(device))),
    );
    let item = stored(&change, 4);
    assert_eq!(item.kind, AttentionKind::None);
    let announced = item
        .resolved
        .expect("the transition carries the resolution");
    assert_eq!(announced.approval_id, approval);
    assert_eq!(announced.outcome, ApprovalOutcome::Approved);
    assert_eq!(announced.by, catalog::Actor::Device(device));

    let repeated = step(
        change.seen,
        SessionStatus::Running,
        None,
        Some(&resolved(approval, work_queue::Actor::Master)),
    );
    assert_eq!(repeated.change, AttentionChange::Keep);
}

#[test]
fn a_resolution_coalesced_with_an_interruption_moves_to_interrupted_carrying_it() {
    let approval = approval();
    let end = turn_end(TurnEnd::Interrupted {
        effects: Effects::None,
        reason: InterruptReason::Crash,
    });
    let change = step(
        Seen::fresh(SessionStatus::AwaitingApproval(
            approval,
            std::num::NonZeroU32::MIN,
        )),
        SessionStatus::Idle,
        Some(&end),
        Some(&ApprovalNotice::Resolved {
            approval_id: approval,
            outcome: session_runtime::re_exports::ApprovalOutcome::Interrupted,
            by: work_queue::Actor::Master,
        }),
    );
    let item = stored(&change, 5);
    assert_eq!(
        item.kind,
        AttentionKind::Interrupted {
            item_id: end.item_id,
            effects: Effects::None,
        }
    );
    assert_eq!(
        item.resolved.map(|resolved| resolved.outcome),
        Some(ApprovalOutcome::Interrupted)
    );
}

#[test]
fn turn_ends_announce_once_and_stops_draw_no_attention() {
    let failed = turn_end(TurnEnd::Failed {
        effects: Effects::None,
        class: FailureClass::ProviderTimeout,
        message: None,
        detail: None,
    });
    let change = step(
        Seen::fresh(SessionStatus::Running),
        SessionStatus::Idle,
        Some(&failed),
        None,
    );
    let item = stored(&change, 6);
    assert_eq!(
        item.kind,
        AttentionKind::TurnFailed {
            turn_id: failed.turn_id,
            class: FailureClass::ProviderTimeout,
        }
    );
    assert_eq!(item.resolved, None);
    let again = step(change.seen, SessionStatus::Idle, Some(&failed), None);
    assert_eq!(again.change, AttentionChange::Keep);

    let stopped = turn_end(TurnEnd::Stopped {
        stop_item_id: None,
        effects: Effects::None,
    });
    let change = step(
        Seen::fresh(SessionStatus::Running),
        SessionStatus::Idle,
        Some(&stopped),
        None,
    );
    assert_eq!(change.change, AttentionChange::Keep);
}

#[test]
fn an_unreadable_detail_is_left_out_of_the_feed() {
    let entry = AttentionEntry {
        session_id: SessionId::random().expect("entropy"),
        project_id: ProjectId::random().expect("entropy"),
        record: AttentionRecord {
            state: AttentionState::AwaitingApproval {
                approval_id: approval(),
                turn_id: None,
            },
            at: now(),
            seq: ChangeSeq::try_from(1_u64).expect("seq"),
            detail: Some(catalog::AttentionDetail::try_from(vec![9, 0, 1]).expect("detail")),
        },
        resolved: None,
    };
    assert_eq!(AttentionItem::from_entry(entry), None);
}

fn waiting(oldest: ApprovalId, count: u32) -> SessionStatus {
    SessionStatus::AwaitingApproval(oldest, std::num::NonZeroU32::new(count).expect("count"))
}

#[test]
fn resolving_one_of_several_approvals_keeps_waiting_on_the_next_oldest() {
    let (first, second) = (approval(), approval());
    let (first_request, second_request) = (requested(first, "one"), requested(second, "two"));
    let opened = transition(
        Seen::fresh(SessionStatus::Running),
        waiting(first, 1),
        Notices {
            last_turn: None,
            last_approval: None,
            oldest_pending: Some(&first_request),
            waiting_plan: None,
            open_choice: None,
        },
        now(),
    )
    .expect("transition");
    let grown = transition(
        opened.seen,
        waiting(first, 2),
        Notices {
            last_turn: None,
            last_approval: None,
            oldest_pending: Some(&first_request),
            waiting_plan: None,
            open_choice: None,
        },
        now(),
    )
    .expect("transition");
    let item = stored(&grown, 7);
    assert!(matches!(
        item.kind,
        AttentionKind::AwaitingApproval { approval_id, count: 2, .. } if approval_id == first
    ));

    let answered = resolved(first, work_queue::Actor::Master);
    let next = transition(
        grown.seen,
        waiting(second, 1),
        Notices {
            last_turn: None,
            last_approval: Some(&answered),
            oldest_pending: Some(&second_request),
            waiting_plan: None,
            open_choice: None,
        },
        now(),
    )
    .expect("transition");
    assert_eq!(
        next.resolved
            .approval
            .map(|resolution| resolution.approval_id),
        Some(first)
    );
    let item = stored(&next, 8);
    assert!(matches!(
        item.kind,
        AttentionKind::AwaitingApproval { approval_id, count: 1, .. } if approval_id == second
    ));

    let again = transition(
        next.seen,
        waiting(second, 1),
        Notices {
            last_turn: None,
            last_approval: Some(&answered),
            oldest_pending: Some(&second_request),
            waiting_plan: None,
            open_choice: None,
        },
        now(),
    )
    .expect("transition");
    assert_eq!(again.change, AttentionChange::Keep);
    assert_eq!(
        again.resolved.approval, None,
        "a resolution is announced once"
    );
}

#[test]
fn a_pending_status_without_its_request_is_an_error() {
    let (oldest, other) = (approval(), requested(approval(), "other"));
    for pending in [None, Some(&other)] {
        let error = transition(
            Seen::fresh(SessionStatus::Running),
            waiting(oldest, 1),
            Notices {
                last_turn: None,
                last_approval: None,
                oldest_pending: pending,
                waiting_plan: None,
                open_choice: None,
            },
            now(),
        )
        .expect_err("inconsistent update");
        assert_eq!(error.kind(), ErrorKind::Internal);
    }
}
