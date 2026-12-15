//! Stop's effect on item state.

use hn_code_work_queue::{
    ControlPayload, EndedBy, ErrorKind, FinishOutcome, ItemPayload, ItemState, Lane,
    QueueChangeKind, StateKind, StopScope, StopTarget, Title, WorkQueue,
};

use crate::fixtures::{
    add, claim, device, empty_queue, enqueue_command, enqueue_turn, expect_err, item, lane_order,
    master, queue_of,
};

fn stop_id() -> hn_code_work_queue::re_exports::ItemId {
    item(50)
}

fn running_and_queued() -> WorkQueue {
    let mut queue = queue_of(&[enqueue_turn("run"), enqueue_turn("next")]);
    claim(&mut queue, 1);
    queue
}

fn target(id: u8, prior: StateKind, result: StateKind) -> StopTarget {
    StopTarget {
        item: item(id),
        prior,
        result,
    }
}

#[test]
fn control_row_is_born_terminal_and_never_queued() {
    let plan = running_and_queued()
        .plan_stop(stop_id(), StopScope::RunningTurn, device())
        .unwrap();
    let row = plan.mutations()[0].item();
    assert_eq!(row.id(), stop_id());
    assert_eq!(row.lane(), &Lane::Control);
    assert_eq!(row.state(), &ItemState::Succeeded);
    assert_eq!(row.finished_at(), Some(device().at));
    assert!(row.resources().is_empty());
    assert_eq!(
        row.payload(),
        &ItemPayload::Control(ControlPayload::Stop(StopScope::RunningTurn))
    );
}

#[test]
fn running_turn_scope_stops_the_turn_and_leaves_the_queue_alone() {
    let mut queue = running_and_queued();
    let plan = queue
        .plan_stop(stop_id(), StopScope::RunningTurn, device())
        .unwrap();
    assert_eq!(
        plan.targets(),
        [target(1, StateKind::Running, StateKind::Stopping)]
    );
    assert_eq!(plan.mutations()[1].change(), QueueChangeKind::StopRequested);
    queue.apply(plan.into_mutations());
    assert_eq!(lane_order(&queue, &Lane::Turn), [item(1), item(2)]);
    assert_eq!(
        queue.item(item(2)).unwrap().state(),
        &ItemState::Queued,
        "Stop does not clear the queue"
    );
}

#[test]
fn running_turn_scope_with_nothing_running_has_no_targets() {
    let plan = queue_of(&[enqueue_turn("a")])
        .plan_stop(stop_id(), StopScope::RunningTurn, device())
        .unwrap();
    assert!(plan.targets().is_empty());
    assert_eq!(plan.mutations().len(), 1, "only the audit row");
}

#[test]
fn item_scope_cancels_a_queued_target_attributed_to_the_stop() {
    let plan = running_and_queued()
        .plan_stop(stop_id(), StopScope::Item(item(2)), device())
        .unwrap();
    assert_eq!(
        plan.targets(),
        [target(2, StateKind::Queued, StateKind::Cancelled)]
    );
    assert_eq!(
        plan.mutations()[1].item().state(),
        &ItemState::Cancelled {
            by: EndedBy {
                actor: device().by,
                stop_item: Some(stop_id())
            }
        }
    );
}

#[test]
fn item_scope_reaches_other_lanes() {
    let mut queue = running_and_queued();
    add(&mut queue, 3, &enqueue_command());
    claim(&mut queue, 3);
    let plan = queue
        .plan_stop(stop_id(), StopScope::Item(item(3)), device())
        .unwrap();
    assert_eq!(
        plan.targets(),
        [target(3, StateKind::Running, StateKind::Stopping)]
    );
}

#[test]
fn everything_scope_stops_running_items_in_all_lanes_and_cancels_all_queued() {
    let mut queue = running_and_queued();
    add(&mut queue, 3, &enqueue_command());
    add(&mut queue, 4, &enqueue_command());
    claim(&mut queue, 3);
    let plan = queue
        .plan_stop(stop_id(), StopScope::Everything, device())
        .unwrap();
    assert_eq!(
        plan.targets(),
        [
            target(1, StateKind::Running, StateKind::Stopping),
            target(2, StateKind::Queued, StateKind::Cancelled),
            target(3, StateKind::Running, StateKind::Stopping),
            target(4, StateKind::Queued, StateKind::Cancelled),
        ]
    );
}

#[test]
fn already_stopping_target_is_a_no_op_that_reports_its_state() {
    let mut queue = running_and_queued();
    let first = queue
        .plan_stop(stop_id(), StopScope::RunningTurn, device())
        .unwrap();
    queue.apply(first.into_mutations());
    let second = queue
        .plan_stop(item(51), StopScope::RunningTurn, device())
        .unwrap();
    assert_eq!(
        second.targets(),
        [target(1, StateKind::Stopping, StateKind::Stopping)]
    );
    assert_eq!(second.mutations().len(), 1, "only the audit row");
}

#[test]
fn stop_of_an_item_not_in_the_queue_is_not_found() {
    let kind = expect_err(empty_queue().plan_stop(stop_id(), StopScope::Item(item(9)), device()));
    assert_eq!(kind, ErrorKind::ItemNotFound { item: item(9) });
}

#[test]
fn terminal_target_loaded_from_the_store_is_a_no_op_reporting_its_state() {
    let mut queue = running_and_queued();
    let finished = queue
        .finish(item(1), FinishOutcome::Succeeded, master())
        .unwrap();
    let row = finished[0].item().clone();
    queue.apply(finished);
    let plan = queue.plan_stop_terminal(stop_id(), &row, device()).unwrap();
    assert_eq!(
        plan.targets(),
        [target(1, StateKind::Succeeded, StateKind::Succeeded)]
    );
    assert_eq!(plan.mutations().len(), 1);
}

#[test]
fn plan_stop_terminal_rejects_a_live_target() {
    let queue = running_and_queued();
    let live = queue.item(item(1)).unwrap().clone();
    let kind = expect_err(queue.plan_stop_terminal(stop_id(), &live, device()));
    assert_eq!(kind, ErrorKind::InvalidItem { field: "state" });
}

#[test]
fn natural_completion_after_stop_records_the_real_outcome() {
    let mut queue = running_and_queued();
    let stop = queue
        .plan_stop(stop_id(), StopScope::RunningTurn, device())
        .unwrap();
    queue.apply(stop.into_mutations());
    let finished = queue
        .finish(item(1), FinishOutcome::Succeeded, master())
        .unwrap();
    assert_eq!(finished[0].item().state(), &ItemState::Succeeded);
}

#[test]
fn stopped_outcome_requires_a_requested_stop() {
    let queue = running_and_queued();
    let result = queue.finish(
        item(1),
        FinishOutcome::Stopped {
            by: EndedBy {
                actor: device().by,
                stop_item: None,
            },
        },
        master(),
    );
    assert!(matches!(
        expect_err(result),
        ErrorKind::InvalidTransition { .. }
    ));
}

#[test]
fn rename_record_is_born_terminal_in_the_control_lane() {
    let title = Title::new("new name").unwrap();
    let mutation = empty_queue()
        .record_set_title(item(9), title.clone(), device())
        .unwrap();
    assert_eq!(mutation.item().lane(), &Lane::Control);
    assert_eq!(mutation.item().state(), &ItemState::Succeeded);
    assert_eq!(
        mutation.item().payload(),
        &ItemPayload::Control(ControlPayload::SetTitle(title))
    );
}
