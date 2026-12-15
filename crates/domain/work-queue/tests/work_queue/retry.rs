//! Retry only on Failed, Interrupted or Stopped.

use hn_code_work_queue::{
    Delivery, Effects, EndedBy, ErrorKind, FailureClass, InterruptReason, ItemState, Lane, Mode,
    QueueChangeKind, RetryCommand, StateKind, TurnOverrides, WorkItem,
};

use crate::fixtures::{
    at, command_payload, device, empty_queue, enqueue_turn, expect_err, item, lane_order, parts,
    queue_of, turn, turn_payload,
};

fn row(state: ItemState) -> WorkItem {
    with_state(parts(1, Lane::Turn, turn_payload("x"), 1), state)
}

fn with_state(mut row: hn_code_work_queue::WorkItemParts, state: ItemState) -> WorkItem {
    if state.is_executing() {
        row.claimed_at = Some(at(1));
    }
    if state.kind() == StateKind::Stopping {
        row.cancel_requested_at = Some(at(1));
    }
    if state.is_terminal() {
        row.finished_at = Some(at(1));
    }
    if state.kind() == StateKind::Delivered {
        row.delivery = Delivery::Steer;
    }
    row.state = state;
    WorkItem::try_from(row).unwrap()
}

fn failed() -> ItemState {
    ItemState::Failed {
        class: FailureClass::Internal,
        message: None,
    }
}

fn all_states() -> Vec<ItemState> {
    let by = EndedBy {
        actor: device().by,
        stop_item: None,
    };
    vec![
        ItemState::Queued,
        ItemState::Running,
        ItemState::Stopping,
        ItemState::Succeeded,
        failed(),
        ItemState::Stopped { by },
        ItemState::Interrupted {
            effects: Effects::Possible,
            reason: InterruptReason::Crash,
        },
        ItemState::Cancelled { by },
        ItemState::Delivered { turn: turn(1) },
    ]
}

fn command() -> RetryCommand {
    RetryCommand {
        item: item(1),
        overrides: None,
    }
}

#[test]
fn retry_is_allowed_only_on_failed_interrupted_and_stopped() {
    let queue = empty_queue();
    let mut allowed = Vec::new();
    for state in all_states() {
        let kind = state.kind();
        match queue.retry(item(2), &command(), &row(state), device()) {
            Ok(_) => allowed.push(kind),
            Err(error) => assert_eq!(
                error.kind(),
                ErrorKind::NotRetryable {
                    item: item(1),
                    state: kind
                }
            ),
        }
    }
    assert_eq!(
        allowed,
        [
            StateKind::Failed,
            StateKind::Stopped,
            StateKind::Interrupted
        ]
    );
}

#[test]
fn retry_creates_a_new_item_at_the_lane_tail_linking_the_original_with_its_payload() {
    let mut queue = queue_of(&[enqueue_turn("waiting")]);
    let original = row(failed());
    let mutation = queue
        .retry(item(9), &command(), &original, device())
        .unwrap();
    assert_eq!(mutation.change(), QueueChangeKind::Enqueued);
    let retried = mutation.item().clone();
    assert_eq!(retried.retry_of(), Some(original.id()));
    assert_eq!(retried.payload(), original.payload());
    assert_eq!(retried.lane(), original.lane());
    assert_eq!(retried.state(), &ItemState::Queued);
    assert_eq!(retried.revision().get(), 1);
    queue.apply([mutation]);
    assert_eq!(lane_order(&queue, &Lane::Turn), [item(1), item(9)]);
}

#[test]
fn retry_copies_overrides_unless_new_ones_are_given() {
    let queue = empty_queue();
    let old = TurnOverrides {
        profile: None,
        mode: Some(Mode::Plan),
    };
    let mut original_parts = parts(1, Lane::Turn, turn_payload("x"), 1);
    original_parts.overrides = old;
    let original = with_state(original_parts, failed());
    let copied = queue
        .retry(item(2), &command(), &original, device())
        .unwrap();
    assert_eq!(copied.item().overrides(), old);
    let new = TurnOverrides {
        profile: None,
        mode: Some(Mode::Agent),
    };
    let replaced = queue
        .retry(
            item(2),
            &RetryCommand {
                item: item(1),
                overrides: Some(new),
            },
            &original,
            device(),
        )
        .unwrap();
    assert_eq!(replaced.item().overrides(), new);
}

#[test]
fn retry_rejects_overrides_on_a_workspace_item_and_a_command_naming_another_item() {
    let queue = empty_queue();
    let original = with_state(parts(1, Lane::Workspace, command_payload(), 1), failed());
    let overrides = TurnOverrides {
        profile: None,
        mode: Some(Mode::Agent),
    };
    let result = queue.retry(
        item(2),
        &RetryCommand {
            item: item(1),
            overrides: Some(overrides),
        },
        &original,
        device(),
    );
    assert_eq!(
        expect_err(result),
        ErrorKind::InvalidItem { field: "overrides" }
    );
    let other = RetryCommand {
        item: item(3),
        overrides: None,
    };
    assert_eq!(
        expect_err(queue.retry(item(2), &other, &original, device())),
        ErrorKind::InvalidItem { field: "retry_of" }
    );
}

#[test]
fn retry_never_changes_the_original() {
    let queue = empty_queue();
    let original = row(failed());
    let before = original.clone();
    queue
        .retry(item(2), &command(), &original, device())
        .unwrap();
    assert_eq!(original, before);
}

#[test]
fn retry_of_a_steer_item_is_a_normal_turn() {
    let mut steer_parts = parts(1, Lane::Turn, turn_payload("x"), 1);
    steer_parts.delivery = Delivery::Steer;
    let original = with_state(steer_parts, failed());
    let retried = empty_queue()
        .retry(item(2), &command(), &original, device())
        .unwrap();
    assert_eq!(retried.item().delivery(), Delivery::NextTurn);
}
