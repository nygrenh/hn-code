//! Read validation: rows that break an invariant are rejected.

use hn_code_work_queue::{
    Actor, Delivery, EndedBy, ErrorKind, FailureClass, ItemPayload, ItemState, Lane, LaneKey, Mode,
    ResourceRequest, ResourceSet, TurnOverrides, TurnPayload, WorkItem, WorkItemParts, WorkQueue,
};

use crate::fixtures::{
    at, command_payload, config, expect_err, item, parts, queued_row, running_row, title_payload,
    turn, turn_payload,
};

fn invalid(row: WorkItemParts, field: &'static str) {
    assert_eq!(
        expect_err(WorkItem::try_from(row)),
        ErrorKind::InvalidItem { field }
    );
}

fn turn_row() -> WorkItemParts {
    parts(1, Lane::Turn, turn_payload("x"), 1)
}

#[test]
fn valid_row_round_trips_through_parts() {
    let row = turn_row();
    let item = WorkItem::try_from(row.clone()).unwrap();
    assert_eq!(WorkItemParts::from(item), row);
}

#[test]
fn lane_and_kind_must_match() {
    let mut row = turn_row();
    row.lane = Lane::Workspace;
    row.resources = ResourceSet::new([
        ResourceRequest::folder_exclusive(),
        ResourceRequest::session_active(),
    ]);
    invalid(row, "lane");
    invalid(
        parts(
            1,
            Lane::Subagent(LaneKey::new("a").unwrap()),
            turn_payload("x"),
            1,
        ),
        "lane",
    );
}

#[test]
fn control_row_must_be_succeeded() {
    let payload = ItemPayload::Control(hn_code_work_queue::ControlPayload::Stop(
        hn_code_work_queue::StopScope::Everything,
    ));
    invalid(parts(1, Lane::Control, payload, 0), "state");
}

#[test]
fn steer_is_only_valid_on_the_turn_kind() {
    let mut row = parts(
        1,
        Lane::Turn,
        ItemPayload::Turn(TurnPayload::Regenerate { turn: turn(1) }),
        1,
    );
    row.delivery = Delivery::Steer;
    invalid(row, "delivery");
    let mut row = parts(1, Lane::Workspace, command_payload(), 1);
    row.delivery = Delivery::Steer;
    invalid(row, "delivery");
}

#[test]
fn delivered_row_must_be_a_steer_item() {
    let mut row = turn_row();
    row.state = ItemState::Delivered { turn: turn(1) };
    row.finished_at = Some(at(1));
    invalid(row, "delivery");
}

#[test]
fn overrides_are_only_valid_on_turn_family_kinds() {
    let overrides = TurnOverrides {
        profile: None,
        mode: Some(Mode::Ask),
    };
    let mut row = parts(1, Lane::Workspace, command_payload(), 1);
    row.overrides = overrides;
    invalid(row, "overrides");
    let mut row = parts(1, background_lane(), title_payload(), 1);
    row.overrides = overrides;
    invalid(row, "overrides");
}

fn background_lane() -> Lane {
    Lane::Background(LaneKey::new("title").unwrap())
}

#[test]
fn finish_time_must_be_set_exactly_on_terminal_states() {
    let mut row = turn_row();
    row.finished_at = Some(at(1));
    invalid(row, "finished_at");
    let mut row = turn_row();
    row.state = ItemState::Failed {
        class: FailureClass::Internal,
        message: None,
    };
    invalid(row, "finished_at");
    let mut row = turn_row();
    row.state = ItemState::Cancelled {
        by: EndedBy {
            actor: Actor::Master,
            stop_item: None,
        },
    };
    invalid(row, "finished_at");
}

#[test]
fn stopping_row_needs_a_cancel_time_and_executing_row_a_claim_time() {
    let mut row = turn_row();
    row.state = ItemState::Stopping;
    row.claimed_at = Some(at(1));
    invalid(row, "cancel_requested_at");
    let mut row = turn_row();
    row.state = ItemState::Running;
    invalid(row, "claimed_at");
}

#[test]
fn declared_resources_must_include_the_required_admission_resources() {
    let mut row = turn_row();
    row.resources = ResourceSet::default();
    invalid(row, "resources");
    let mut row = parts(1, Lane::Workspace, command_payload(), 1);
    row.resources = ResourceSet::new([
        ResourceRequest::folder_shared(),
        ResourceRequest::session_active(),
    ]);
    invalid(row, "resources");
}

#[test]
fn restore_rejects_terminal_rows_repeated_positions_and_two_executing_items_in_a_lane() {
    let invalid_field = |rows: Vec<WorkItem>, field: &'static str| {
        assert_eq!(
            expect_err(WorkQueue::restore(config(), rows)),
            ErrorKind::InvalidItem { field }
        );
    };
    let mut done = turn_row();
    done.state = ItemState::Succeeded;
    done.finished_at = Some(at(1));
    invalid_field(vec![WorkItem::try_from(done).unwrap()], "state");
    invalid_field(
        vec![
            queued_row(1, Lane::Turn, turn_payload("a"), 5),
            queued_row(2, Lane::Turn, turn_payload("b"), 5),
        ],
        "position",
    );
    invalid_field(
        vec![
            running_row(1, Lane::Turn, turn_payload("a"), 1),
            running_row(2, Lane::Turn, turn_payload("b"), 2),
        ],
        "state",
    );
}

#[test]
fn restore_rejects_a_repeated_item_id() {
    let rows = vec![
        queued_row(1, Lane::Turn, turn_payload("a"), 1),
        queued_row(1, Lane::Turn, turn_payload("b"), 2),
    ];
    assert_eq!(
        expect_err(WorkQueue::restore(config(), rows)),
        ErrorKind::DuplicateItem { item: item(1) }
    );
}
