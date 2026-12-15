//! Crash recovery classification.

use hn_code_work_queue::{
    AttemptAction, AttemptState, Effects, ErrorKind, ExecutionAttempt, InterruptReason,
    Interruption, ItemState, Lane, QueueChangeKind, Requeue, StateKind, StopScope, WorkItem,
    WorkQueue, classify_interruption,
    re_exports::{AttemptId, ToolCallId},
};

use crate::fixtures::{
    background, claim, command_payload, config, device, enqueue_command, enqueue_title,
    enqueue_turn, expect_err, item, master, queue_of, queued_row, running_row, title_payload,
    turn_payload,
};

fn attempt(id: u8, owner: u8, state: AttemptState) -> ExecutionAttempt {
    ExecutionAttempt {
        id: AttemptId::from_bytes([id; 16]),
        item: item(owner),
        action: AttemptAction::Tool(ToolCallId::from_bytes([id; 16])),
        state,
    }
}

fn running_turn() -> WorkItem {
    running_row(1, Lane::Turn, turn_payload("x"), 1)
}

fn effects(item: &WorkItem, attempts: &[ExecutionAttempt]) -> Effects {
    classify_interruption(item, attempts).unwrap().effects
}

#[test]
fn turn_with_no_attempts_has_no_effects() {
    assert_eq!(effects(&running_turn(), &[]), Effects::None);
}

#[test]
fn turn_with_a_started_attempt_has_possible_effects() {
    let attempts = [attempt(1, 1, AttemptState::Started)];
    assert_eq!(effects(&running_turn(), &attempts), Effects::Possible);
}

#[test]
fn turn_whose_attempts_all_finished_has_no_effects() {
    let attempts = [attempt(1, 1, AttemptState::Finished)];
    assert_eq!(effects(&running_turn(), &attempts), Effects::None);
}

#[test]
fn another_items_started_attempt_does_not_count() {
    let attempts = [attempt(1, 2, AttemptState::Started)];
    assert_eq!(effects(&running_turn(), &attempts), Effects::None);
}

#[test]
fn workspace_item_effects_follow_its_attempt() {
    let row = running_row(1, Lane::Workspace, command_payload(), 1);
    assert_eq!(effects(&row, &[]), Effects::None);
    let prepare = ExecutionAttempt {
        action: AttemptAction::WorkspaceAction,
        ..attempt(1, 1, AttemptState::Started)
    };
    assert_eq!(effects(&row, &[prepare]), Effects::Possible);
}

#[test]
fn only_auto_title_may_be_requeued_by_policy() {
    let title = running_row(1, background("title"), title_payload(), 1);
    assert_eq!(
        classify_interruption(&title, &[]).unwrap(),
        Interruption {
            effects: Effects::None,
            requeue: Requeue::ByPolicy
        }
    );
    let turn = classify_interruption(&running_turn(), &[]).unwrap();
    assert_eq!(
        turn.requeue,
        Requeue::Never,
        "effects none still never re-runs"
    );
    let workspace = running_row(1, Lane::Workspace, command_payload(), 1);
    assert_eq!(
        classify_interruption(&workspace, &[]).unwrap().requeue,
        Requeue::Never
    );
}

#[test]
fn classification_rejects_an_item_that_is_not_executing() {
    let queued = queued_row(1, Lane::Turn, turn_payload("x"), 1);
    assert_eq!(
        expect_err(classify_interruption(&queued, &[])),
        ErrorKind::NotRecoverable {
            item: item(1),
            state: StateKind::Queued
        }
    );
}

#[test]
fn recovery_interrupts_running_and_stopping_items_and_keeps_queued_items() {
    let mut queue = queue_of(&[enqueue_turn("a"), enqueue_command(), enqueue_turn("b")]);
    claim(&mut queue, 1);
    claim(&mut queue, 2);
    let stop = queue
        .plan_stop(item(50), StopScope::Item(item(2)), device())
        .unwrap();
    queue.apply(stop.into_mutations());
    let attempts = [attempt(1, 2, AttemptState::Started)];
    let plan = queue
        .plan_recovery(&attempts, InterruptReason::Crash, master())
        .unwrap();
    assert_eq!(plan.items().len(), 2);
    assert_eq!(plan.attempts_to_close().len(), 1);
    let states: Vec<_> = plan
        .mutations()
        .iter()
        .map(|mutation| mutation.item().state().clone())
        .collect();
    assert!(states.contains(&ItemState::Interrupted {
        effects: Effects::None,
        reason: InterruptReason::Crash
    }));
    assert!(states.contains(&ItemState::Interrupted {
        effects: Effects::Possible,
        reason: InterruptReason::Crash
    }));
    assert!(
        plan.mutations()
            .iter()
            .all(|mutation| mutation.change() == QueueChangeKind::Finished)
    );
    queue.apply(plan.into_mutations());
    assert!(queue.item(item(1)).is_none());
    assert!(queue.item(item(2)).is_none());
    assert_eq!(queue.item(item(3)).unwrap().state(), &ItemState::Queued);
}

#[test]
fn recovery_records_a_shutdown_reason() {
    let mut queue = queue_of(&[enqueue_title("title")]);
    claim(&mut queue, 1);
    let plan = queue
        .plan_recovery(&[], InterruptReason::Shutdown, master())
        .unwrap();
    assert_eq!(
        plan.mutations()[0].item().state(),
        &ItemState::Interrupted {
            effects: Effects::None,
            reason: InterruptReason::Shutdown
        }
    );
}

#[test]
fn recovery_of_an_idle_queue_closes_stray_attempts_and_changes_no_item() {
    let queue = WorkQueue::restore(
        config(),
        vec![queued_row(1, Lane::Turn, turn_payload("x"), 1)],
    )
    .unwrap();
    let attempts = [
        attempt(1, 9, AttemptState::Started),
        attempt(2, 9, AttemptState::Finished),
    ];
    let plan = queue
        .plan_recovery(&attempts, InterruptReason::Crash, master())
        .unwrap();
    assert!(plan.mutations().is_empty());
    assert_eq!(plan.attempts_to_close(), [AttemptId::from_bytes([1; 16])]);
}
