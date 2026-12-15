//! Queue edits: revision preconditions and same-lane anchors.

use hn_code_work_queue::{
    Delivery, EditCommand, EndedBy, ErrorKind, FinishOutcome, ItemKind, ItemPayload, ItemRevision,
    ItemState, Lane, LanePosition, Mode, MoveTo, QueueChangeKind, QueueLimitKind, QueueLimits,
    StateKind, TurnOverrides, TurnPayload, WorkItem, WorkQueue,
};

use crate::fixtures::{
    claim, command_payload, config, device, empty_queue, enqueue_command, enqueue_turn, expect_err,
    item, lane_order, limited_queue, master, message, queue_of, queued_row, running_row, turn,
    turn_payload,
};

fn first() -> ItemRevision {
    ItemRevision::INITIAL
}

fn moved(id: u8, to: MoveTo) -> EditCommand {
    EditCommand::Move {
        item: item(id),
        expected: first(),
        to,
    }
}

fn moved_current(queue: &WorkQueue, id: u8, to: MoveTo) -> EditCommand {
    EditCommand::Move {
        item: item(id),
        expected: queue.item(item(id)).unwrap().revision(),
        to,
    }
}

fn apply_edit(queue: &mut WorkQueue, command: &EditCommand) {
    let mutations = queue.edit(command, device()).unwrap();
    queue.apply(mutations);
}

fn three_turns() -> WorkQueue {
    queue_of(&[enqueue_turn("a"), enqueue_turn("b"), enqueue_turn("c")])
}

fn set_steer(id: u8) -> EditCommand {
    EditCommand::SetOptions {
        item: item(id),
        expected: first(),
        delivery: Some(Delivery::Steer),
        overrides: None,
    }
}

#[test]
fn move_to_head_tail_before_and_after_reorder_within_the_lane() {
    let mut queue = three_turns();
    apply_edit(&mut queue, &moved(3, MoveTo::Head));
    assert_eq!(lane_order(&queue, &Lane::Turn), [item(3), item(1), item(2)]);
    apply_edit(&mut queue, &moved(1, MoveTo::Tail));
    assert_eq!(lane_order(&queue, &Lane::Turn), [item(3), item(2), item(1)]);
    let before = moved_current(&queue, 1, MoveTo::Before(item(2)));
    apply_edit(&mut queue, &before);
    assert_eq!(lane_order(&queue, &Lane::Turn), [item(3), item(1), item(2)]);
    let after = moved_current(&queue, 3, MoveTo::After(item(1)));
    apply_edit(&mut queue, &after);
    assert_eq!(lane_order(&queue, &Lane::Turn), [item(1), item(3), item(2)]);
}

#[test]
fn move_advances_only_the_moved_items_revision_and_attributes_it() {
    let queue = three_turns();
    let mutations = queue.edit(&moved(3, MoveTo::Head), device()).unwrap();
    let [mutation] = mutations.as_slice() else {
        panic!("one mutation expected")
    };
    assert_eq!(mutation.change(), QueueChangeKind::Moved);
    assert_eq!(mutation.item().revision().get(), 2);
    assert_eq!(mutation.item().edited(), Some(device()));
}

#[test]
fn move_across_lanes_is_rejected_because_the_anchor_is_not_in_the_lane() {
    let queue = queue_of(&[enqueue_turn("a"), enqueue_command()]);
    let before = queue.clone();
    for to in [MoveTo::Before(item(2)), MoveTo::After(item(2))] {
        let kind = expect_err(queue.edit(&moved(1, to), device()));
        assert_eq!(kind, ErrorKind::AnchorNotInLane { anchor: item(2) });
    }
    assert_eq!(queue, before);
}

#[test]
fn anchor_that_does_not_exist_is_rejected() {
    let queue = three_turns();
    let kind = expect_err(queue.edit(&moved(1, MoveTo::After(item(99))), device()));
    assert_eq!(kind, ErrorKind::AnchorNotInLane { anchor: item(99) });
}

#[test]
fn item_cannot_anchor_its_own_move() {
    let queue = three_turns();
    let kind = expect_err(queue.edit(&moved(1, MoveTo::Before(item(1))), device()));
    assert_eq!(
        kind,
        ErrorKind::InvalidAnchor {
            anchor: item(1),
            state: StateKind::Queued
        }
    );
}

#[test]
fn move_before_a_running_item_is_rejected_but_after_it_is_allowed() {
    let mut queue = three_turns();
    claim(&mut queue, 1);
    let kind = expect_err(queue.edit(&moved(3, MoveTo::Before(item(1))), device()));
    assert_eq!(
        kind,
        ErrorKind::InvalidAnchor {
            anchor: item(1),
            state: StateKind::Running
        }
    );
    apply_edit(&mut queue, &moved(3, MoveTo::After(item(1))));
    assert_eq!(lane_order(&queue, &Lane::Turn), [item(1), item(3), item(2)]);
}

#[test]
fn move_to_head_stays_behind_the_running_item() {
    let mut queue = three_turns();
    claim(&mut queue, 1);
    apply_edit(&mut queue, &moved(3, MoveTo::Head));
    assert_eq!(lane_order(&queue, &Lane::Turn), [item(1), item(3), item(2)]);
}

#[test]
fn move_with_no_integer_midpoint_renumbers_and_keeps_order() {
    let rows = vec![
        running_row(1, Lane::Turn, turn_payload("r"), 10),
        queued_row(2, Lane::Turn, turn_payload("a"), 11),
        queued_row(3, Lane::Turn, turn_payload("b"), 12),
        queued_row(4, Lane::Turn, turn_payload("c"), 13),
    ];
    let mut queue = WorkQueue::restore(config(), rows).unwrap();
    let mutations = queue
        .edit(&moved(4, MoveTo::Before(item(3))), device())
        .unwrap();
    assert_eq!(mutations.len(), 3, "every queued item is renumbered");
    for mutation in &mutations {
        assert_eq!(mutation.change(), QueueChangeKind::Moved);
    }
    queue.apply(mutations);
    assert_eq!(
        lane_order(&queue, &Lane::Turn),
        [item(1), item(2), item(4), item(3)]
    );
    assert_eq!(
        queue.item(item(1)).unwrap().position(),
        LanePosition::new(10)
    );
}

#[test]
fn renumbering_leaves_neighbour_revisions_valid_for_later_edits() {
    let rows = vec![
        queued_row(2, Lane::Turn, turn_payload("a"), 11),
        queued_row(3, Lane::Turn, turn_payload("b"), 12),
        queued_row(4, Lane::Turn, turn_payload("c"), 13),
    ];
    let mut queue = WorkQueue::restore(config(), rows).unwrap();
    apply_edit(&mut queue, &moved(4, MoveTo::Before(item(3))));
    assert_eq!(queue.item(item(4)).unwrap().revision().get(), 2);
    assert_eq!(queue.item(item(2)).unwrap().revision(), first());
    assert_eq!(queue.item(item(3)).unwrap().revision(), first());
}

#[test]
fn stale_item_revision_is_rejected_for_every_edit_and_changes_nothing() {
    let queue = three_turns();
    let before = queue.clone();
    let stale = ItemRevision::new(9).unwrap();
    let commands = [
        EditCommand::Move {
            item: item(1),
            expected: stale,
            to: MoveTo::Tail,
        },
        EditCommand::Replace {
            item: item(1),
            expected: stale,
            payload: turn_payload("x"),
        },
        EditCommand::SetOptions {
            item: item(1),
            expected: stale,
            delivery: Some(Delivery::Steer),
            overrides: None,
        },
        EditCommand::Cancel {
            item: item(1),
            expected: Some(stale),
        },
    ];
    for command in &commands {
        assert_eq!(
            expect_err(queue.edit(command, device())),
            ErrorKind::StaleRevision {
                expected: stale,
                current: first()
            }
        );
    }
    assert_eq!(queue, before);
}

#[test]
fn an_edit_of_one_item_does_not_make_another_items_revision_stale() {
    let mut queue = three_turns();
    apply_edit(&mut queue, &moved(3, MoveTo::Head));
    apply_edit(&mut queue, &moved(2, MoveTo::Head));
    assert_eq!(lane_order(&queue, &Lane::Turn), [item(2), item(3), item(1)]);
}

#[test]
fn edits_only_apply_to_queued_items() {
    let mut queue = three_turns();
    claim(&mut queue, 1);
    let kind = expect_err(queue.edit(&moved(1, MoveTo::Tail), device()));
    assert_eq!(
        kind,
        ErrorKind::NotQueued {
            item: item(1),
            state: StateKind::Running
        }
    );
}

#[test]
fn edit_of_an_unknown_item_is_not_found() {
    let kind = expect_err(empty_queue().edit(&moved(1, MoveTo::Tail), device()));
    assert_eq!(kind, ErrorKind::ItemNotFound { item: item(1) });
}

#[test]
fn ensure_queued_reports_the_state_of_a_terminal_row() {
    let mut queue = three_turns();
    claim(&mut queue, 1);
    let finished = queue
        .finish(item(1), FinishOutcome::Succeeded, master())
        .unwrap();
    let row: WorkItem = finished[0].item().clone();
    queue.apply(finished);
    assert_eq!(
        expect_err(queue.edit(&moved(1, MoveTo::Tail), device())),
        ErrorKind::ItemNotFound { item: item(1) }
    );
    assert_eq!(
        expect_err(row.ensure_queued()),
        ErrorKind::NotQueued {
            item: item(1),
            state: StateKind::Succeeded
        }
    );
}

#[test]
fn replace_swaps_within_the_message_family() {
    let mut queue = three_turns();
    let payload = ItemPayload::Turn(TurnPayload::EditAndResend {
        turn: turn(1),
        message: message("new"),
    });
    let mutations = queue
        .edit(
            &EditCommand::Replace {
                item: item(1),
                expected: first(),
                payload: payload.clone(),
            },
            device(),
        )
        .unwrap();
    assert_eq!(mutations[0].change(), QueueChangeKind::Replaced);
    queue.apply(mutations);
    assert_eq!(queue.item(item(1)).unwrap().payload(), &payload);
}

#[test]
fn replace_outside_the_kind_family_is_rejected() {
    let queue = three_turns();
    let kind = expect_err(queue.edit(
        &EditCommand::Replace {
            item: item(1),
            expected: first(),
            payload: command_payload(),
        },
        device(),
    ));
    assert_eq!(
        kind,
        ErrorKind::KindMismatch {
            current: ItemKind::Turn,
            requested: ItemKind::Execute
        }
    );
}

#[test]
fn replace_of_a_steer_turn_with_a_regenerate_is_rejected_by_the_steer_invariant() {
    let mut queue = three_turns();
    apply_edit(&mut queue, &set_steer(1));
    let kind = expect_err(queue.edit(
        &EditCommand::Replace {
            item: item(1),
            expected: queue.item(item(1)).unwrap().revision(),
            payload: ItemPayload::Turn(TurnPayload::Regenerate { turn: turn(1) }),
        },
        device(),
    ));
    assert_eq!(kind, ErrorKind::InvalidItem { field: "delivery" });
}

#[test]
fn replace_past_the_byte_bound_is_rejected() {
    let mut queue = limited_queue(QueueLimits {
        max_bytes: 4,
        ..QueueLimits::default()
    });
    queue.apply([queue
        .enqueue(item(1), &enqueue_turn("abcd"), device())
        .unwrap()]);
    let kind = expect_err(queue.edit(
        &EditCommand::Replace {
            item: item(1),
            expected: first(),
            payload: turn_payload("abcde"),
        },
        device(),
    ));
    assert_eq!(
        kind,
        ErrorKind::QueueLimit {
            limit: QueueLimitKind::Bytes
        }
    );
}

#[test]
fn set_options_changes_steer_and_overrides_with_one_revision_and_two_feed_entries() {
    let mut queue = three_turns();
    let overrides = TurnOverrides {
        profile: None,
        mode: Some(Mode::Agent),
    };
    let mutations = queue
        .edit(
            &EditCommand::SetOptions {
                item: item(1),
                expected: first(),
                delivery: Some(Delivery::Steer),
                overrides: Some(overrides),
            },
            device(),
        )
        .unwrap();
    let changes: Vec<_> = mutations.iter().map(|m| m.change()).collect();
    assert_eq!(
        changes,
        [QueueChangeKind::SteerSet, QueueChangeKind::OverridesSet]
    );
    queue.apply(mutations);
    let edited = queue.item(item(1)).unwrap();
    assert_eq!(edited.revision().get(), 2);
    assert_eq!(edited.delivery(), Delivery::Steer);
    assert_eq!(edited.overrides(), overrides);
}

#[test]
fn set_options_with_nothing_to_change_is_rejected() {
    let kind = expect_err(three_turns().edit(
        &EditCommand::SetOptions {
            item: item(1),
            expected: first(),
            delivery: None,
            overrides: None,
        },
        device(),
    ));
    assert_eq!(kind, ErrorKind::InvalidItem { field: "options" });
}

#[test]
fn set_options_rejects_steer_on_a_workspace_item() {
    let queue = queue_of(&[enqueue_command()]);
    let kind = expect_err(queue.edit(&set_steer(1), device()));
    assert_eq!(kind, ErrorKind::InvalidItem { field: "delivery" });
}

#[test]
fn cancel_without_a_revision_is_unconditional_and_removes_the_item() {
    let mut queue = three_turns();
    let mutations = queue
        .edit(
            &EditCommand::Cancel {
                item: item(2),
                expected: None,
            },
            device(),
        )
        .unwrap();
    assert_eq!(mutations[0].change(), QueueChangeKind::Cancelled);
    assert_eq!(
        mutations[0].item().state(),
        &ItemState::Cancelled {
            by: EndedBy {
                actor: device().by,
                stop_item: None
            }
        }
    );
    queue.apply(mutations);
    assert_eq!(lane_order(&queue, &Lane::Turn), [item(1), item(3)]);
}
