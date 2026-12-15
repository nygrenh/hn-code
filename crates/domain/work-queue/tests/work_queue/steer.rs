//! Rule 6: steer pending delivery, delivery, revert in place.

use hn_code_work_queue::{
    Delivery, EditCommand, EndedBy, FailureClass, FinishOutcome, InterruptReason, ItemRevision,
    ItemState, Lane, LaneLimits, QueueChangeKind, StateKind, StopScope, WorkQueue, lane_head,
    re_exports::ItemId,
};

use crate::fixtures::{
    add, claim, device, enqueue_command, enqueue_steer, enqueue_turn, item, lane_order, master,
    queue_of, table, turn,
};

/// A running turn (1) with a normal turn (2) and a steer item (3) behind it.
fn running_with_pending_steer() -> WorkQueue {
    let mut queue = queue_of(&[enqueue_turn("run"), enqueue_turn("next")]);
    claim(&mut queue, 1);
    add(&mut queue, 3, &enqueue_steer("steer"));
    queue
}

fn pending(queue: &WorkQueue) -> Vec<ItemId> {
    queue.pending_steer().iter().map(|item| item.id()).collect()
}

fn runnable(queue: &WorkQueue) -> Vec<ItemId> {
    queue
        .select_runnable(&[], &table(), &LaneLimits::default())
        .runnable_items()
        .collect()
}

fn request_stop(queue: &mut WorkQueue) {
    let stop = queue
        .plan_stop(item(50), StopScope::RunningTurn, device())
        .unwrap();
    queue.apply(stop.into_mutations());
}

#[test]
fn steer_enqueued_while_a_turn_runs_is_pending_delivery() {
    let queue = running_with_pending_steer();
    assert_eq!(queue.item(item(3)).unwrap().delivery(), Delivery::Steer);
    assert_eq!(pending(&queue), [item(3)]);
}

#[test]
fn steer_enqueued_with_no_running_turn_is_a_normal_turn() {
    let queue = queue_of(&[enqueue_steer("s")]);
    assert_eq!(queue.item(item(1)).unwrap().delivery(), Delivery::NextTurn);
    assert!(pending(&queue).is_empty());
    assert_eq!(runnable(&queue), [item(1)]);
}

#[test]
fn pending_steer_is_excluded_from_the_lane_head() {
    let mut queue = queue_of(&[enqueue_turn("run")]);
    claim(&mut queue, 1);
    add(&mut queue, 2, &enqueue_steer("steer"));
    add(&mut queue, 3, &enqueue_turn("next"));
    let head = lane_head(queue.items(), &Lane::Turn).unwrap();
    assert_eq!(head.id(), item(3));
    assert_eq!(runnable(&queue), [], "the running turn occupies the lane");
}

#[test]
fn pending_steer_is_never_claimable() {
    let queue = running_with_pending_steer();
    assert!(queue.claim(item(3), master()).is_err());
}

#[test]
fn boundary_delivers_every_pending_steer_in_lane_order() {
    let mut queue = running_with_pending_steer();
    add(&mut queue, 4, &enqueue_steer("steer 2"));
    let mutations = queue.deliver_steer(turn(9), master()).unwrap();
    let delivered: Vec<_> = mutations.iter().map(|m| m.item().id()).collect();
    assert_eq!(delivered, [item(3), item(4)]);
    for mutation in &mutations {
        assert_eq!(mutation.change(), QueueChangeKind::Delivered);
        assert_eq!(
            mutation.item().state(),
            &ItemState::Delivered { turn: turn(9) }
        );
    }
    queue.apply(mutations);
    assert!(pending(&queue).is_empty());
    assert!(queue.item(item(3)).is_none());
    assert!(
        queue.item(item(2)).is_some(),
        "normal turns are not delivered"
    );
}

#[test]
fn boundary_with_no_pending_steer_plans_nothing() {
    let mut queue = queue_of(&[enqueue_turn("run"), enqueue_turn("next")]);
    claim(&mut queue, 1);
    assert!(queue.deliver_steer(turn(9), master()).unwrap().is_empty());
}

#[test]
fn stopping_turn_has_no_boundary_so_steer_is_not_pending() {
    let mut queue = running_with_pending_steer();
    request_stop(&mut queue);
    assert!(pending(&queue).is_empty());
    assert!(queue.deliver_steer(turn(9), master()).unwrap().is_empty());
}

#[test]
fn undelivered_steer_reverts_at_its_existing_position_when_the_turn_finishes() {
    let mut queue = running_with_pending_steer();
    let position = queue.item(item(3)).unwrap().position();
    let mutations = queue
        .finish(item(1), FinishOutcome::Succeeded, master())
        .unwrap();
    assert_eq!(mutations.len(), 2);
    assert_eq!(mutations[1].change(), QueueChangeKind::RevertedToTurn);
    assert_eq!(mutations[1].item().id(), item(3));
    queue.apply(mutations);
    let reverted = queue.item(item(3)).unwrap();
    assert_eq!(reverted.delivery(), Delivery::NextTurn);
    assert_eq!(reverted.position(), position);
    assert_eq!(reverted.state().kind(), StateKind::Queued);
    assert_eq!(lane_order(&queue, &Lane::Turn), [item(2), item(3)]);
    assert_eq!(runnable(&queue), [item(2)], "the earlier turn goes first");
}

#[test]
fn undelivered_steer_reverts_on_failed_and_stopped_endings_too() {
    let mut failing = running_with_pending_steer();
    let failed = failing
        .finish(
            item(1),
            FinishOutcome::Failed {
                class: FailureClass::Internal,
                message: None,
            },
            master(),
        )
        .unwrap();
    assert_eq!(failed[1].change(), QueueChangeKind::RevertedToTurn);

    let mut stopping = running_with_pending_steer();
    request_stop(&mut stopping);
    let stopped = stopping
        .finish(
            item(1),
            FinishOutcome::Stopped {
                by: EndedBy {
                    actor: device().by,
                    stop_item: Some(item(50)),
                },
            },
            master(),
        )
        .unwrap();
    assert_eq!(stopped[1].change(), QueueChangeKind::RevertedToTurn);
    failing.apply(failed);
    assert!(failing.item(item(3)).is_some());
}

#[test]
fn recovery_reverts_undelivered_steer_in_place() {
    let queue = running_with_pending_steer();
    let plan = queue
        .plan_recovery(&[], InterruptReason::Crash, master())
        .unwrap();
    let reverted = plan
        .mutations()
        .iter()
        .find(|m| m.change() == QueueChangeKind::RevertedToTurn)
        .unwrap();
    assert_eq!(reverted.item().id(), item(3));
    assert_eq!(reverted.item().delivery(), Delivery::NextTurn);
    assert_eq!(
        reverted.item().position(),
        queue.item(item(3)).unwrap().position()
    );
}

#[test]
fn workspace_completion_does_not_revert_steer() {
    let mut queue = running_with_pending_steer();
    add(&mut queue, 4, &enqueue_command());
    claim(&mut queue, 4);
    let mutations = queue
        .finish(item(4), FinishOutcome::Succeeded, master())
        .unwrap();
    assert_eq!(mutations.len(), 1);
    queue.apply(mutations);
    assert_eq!(pending(&queue), [item(3)]);
}

#[test]
fn steer_flag_set_by_an_edit_with_no_running_turn_still_runs_as_a_normal_turn() {
    let mut queue = queue_of(&[enqueue_turn("a")]);
    let mutations = queue
        .edit(
            &EditCommand::SetOptions {
                item: item(1),
                expected: ItemRevision::INITIAL,
                delivery: Some(Delivery::Steer),
                overrides: None,
            },
            device(),
        )
        .unwrap();
    queue.apply(mutations);
    assert_eq!(runnable(&queue), [item(1)]);
    claim(&mut queue, 1);
    assert_eq!(queue.item(item(1)).unwrap().delivery(), Delivery::NextTurn);
}
