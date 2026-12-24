//! Lane keys, the lane/kind table and queue bounds.

use hn_code_work_queue::{
    ControlPayload, Delivery, EnqueueCommand, ErrorKind, ItemKind, ItemPayload, Lane, LaneKey,
    LaneKind, Mode, QueueLimitKind, QueueLimits, StopScope, TurnOverrides,
};

use crate::fixtures::{
    background, command_payload, device, enqueue_command, enqueue_steer, enqueue_title,
    enqueue_turn, expect_err, item, lane_order, limited_queue, queue_of, title_payload,
    turn_payload,
};

#[test]
fn lane_key_rejects_empty_oversized_and_out_of_alphabet_keys() {
    assert!(LaneKey::new("title_1-a").is_ok());
    for bad in ["", "Title", "a b", "é", &"x".repeat(65)] {
        assert!(LaneKey::new(bad).is_err(), "{bad}");
    }
}

#[test]
fn lane_from_columns_requires_a_key_exactly_on_dynamic_lanes() {
    assert_eq!(Lane::new(LaneKind::Turn, "").unwrap(), Lane::Turn);
    assert_eq!(
        Lane::new(LaneKind::Background, "title").unwrap(),
        background("title")
    );
    assert!(Lane::new(LaneKind::Turn, "x").is_err());
    assert!(Lane::new(LaneKind::Background, "").is_err());
    assert!(Lane::new(LaneKind::Subagent, "").is_err());
}

#[test]
fn item_kinds_map_to_the_stored_lane_kind_table() {
    let table = [
        (ItemKind::Turn, LaneKind::Turn),
        (ItemKind::Regenerate, LaneKind::Turn),
        (ItemKind::EditAndResend, LaneKind::Turn),
        (ItemKind::SetPolicy, LaneKind::Turn),
        (ItemKind::SetActiveBranch, LaneKind::Turn),
        (ItemKind::CarryOutPlan, LaneKind::Turn),
        (ItemKind::Summarise, LaneKind::Turn),
        (ItemKind::SelectContextRoot, LaneKind::Turn),
        (ItemKind::Execute, LaneKind::Workspace),
        (ItemKind::GenerateTitle, LaneKind::Background),
        (ItemKind::Stop, LaneKind::Control),
        (ItemKind::SetTitle, LaneKind::Control),
    ];
    assert_eq!(table.len(), ItemKind::ALL.len());
    for (kind, lane) in table {
        assert_eq!(kind.lane_kind(), lane, "{kind}");
    }
    assert!("retry".parse::<ItemKind>().is_err());
}

#[test]
fn enqueue_rejects_payload_in_the_wrong_lane() {
    let none = TurnOverrides::default();
    let wrong = [
        (Lane::Workspace, turn_payload("x")),
        (Lane::Turn, command_payload()),
        (Lane::Turn, title_payload()),
        (background("title"), command_payload()),
        (
            Lane::Subagent(LaneKey::new("a").unwrap()),
            turn_payload("x"),
        ),
    ];
    for (lane, payload) in wrong {
        let kind = expect_err(EnqueueCommand::new(lane, payload, none, Delivery::NextTurn));
        assert_eq!(kind, ErrorKind::InvalidItem { field: "lane" });
    }
}

#[test]
fn control_payloads_can_never_be_enqueued() {
    let stop = ItemPayload::Control(ControlPayload::Stop(StopScope::Everything));
    let result = EnqueueCommand::new(
        Lane::Control,
        stop,
        TurnOverrides::default(),
        Delivery::NextTurn,
    );
    assert_eq!(expect_err(result), ErrorKind::InvalidItem { field: "lane" });
}

#[test]
fn steer_and_overrides_are_rejected_on_kinds_without_them() {
    let steer = EnqueueCommand::new(
        Lane::Workspace,
        command_payload(),
        TurnOverrides::default(),
        Delivery::Steer,
    );
    assert_eq!(
        expect_err(steer),
        ErrorKind::InvalidItem { field: "delivery" }
    );
    let overrides = TurnOverrides {
        profile: None,
        mode: Some(Mode::Plan),
    };
    let commit = EnqueueCommand::new(
        Lane::Workspace,
        command_payload(),
        overrides,
        Delivery::NextTurn,
    );
    assert_eq!(
        expect_err(commit),
        ErrorKind::InvalidItem { field: "overrides" }
    );
}

#[test]
fn enqueue_appends_each_lane_in_fifo_order() {
    let queue = queue_of(&[
        enqueue_turn("a"),
        enqueue_command(),
        enqueue_turn("b"),
        enqueue_title("title"),
        enqueue_turn("c"),
        enqueue_command(),
    ]);
    assert_eq!(lane_order(&queue, &Lane::Turn), [item(1), item(3), item(5)]);
    assert_eq!(lane_order(&queue, &Lane::Workspace), [item(2), item(6)]);
    assert_eq!(lane_order(&queue, &background("title")), [item(4)]);
}

#[test]
fn enqueue_of_a_live_id_is_rejected() {
    let queue = queue_of(&[enqueue_turn("a")]);
    let kind = expect_err(queue.enqueue(item(1), &enqueue_turn("b"), device()));
    assert_eq!(kind, ErrorKind::DuplicateItem { item: item(1) });
}

#[test]
fn enqueue_past_the_item_bound_reports_queue_items() {
    let mut queue = limited_queue(QueueLimits {
        max_items: 1,
        ..QueueLimits::default()
    });
    queue.apply([queue
        .enqueue(item(1), &enqueue_turn("a"), device())
        .unwrap()]);
    let kind = expect_err(queue.enqueue(item(2), &enqueue_turn("b"), device()));
    assert_eq!(
        kind,
        ErrorKind::QueueLimit {
            limit: QueueLimitKind::Items
        }
    );
}

#[test]
fn enqueue_past_the_byte_bound_reports_queue_bytes() {
    let mut queue = limited_queue(QueueLimits {
        max_bytes: 3,
        ..QueueLimits::default()
    });
    queue.apply([queue
        .enqueue(item(1), &enqueue_turn("abc"), device())
        .unwrap()]);
    let kind = expect_err(queue.enqueue(item(2), &enqueue_turn("d"), device()));
    assert_eq!(
        kind,
        ErrorKind::QueueLimit {
            limit: QueueLimitKind::Bytes
        }
    );
}

#[test]
fn planning_does_not_change_the_queue_until_apply() {
    let queue = queue_of(&[enqueue_turn("a")]);
    let before = queue.clone();
    queue
        .enqueue(item(2), &enqueue_steer("b"), device())
        .unwrap();
    queue.claim(item(1), device()).unwrap();
    assert_eq!(queue, before);
}
