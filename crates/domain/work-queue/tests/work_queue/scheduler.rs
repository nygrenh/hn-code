//! Rules 1-7 of the scheduler.

use hn_code_work_queue::{
    Argv, BlockedOn, Contender, Delivery, EditCommand, EndedBy, EnqueueCommand, ErrorKind,
    ExecuteCommand, ExecuteTimeout, FailureClass, FinishOutcome, ItemPayload, ItemRevision, Lane,
    LaneLimits, MoveTo, Resource, ResourceRequest, ResourceSet, StateKind, StopScope, ToolCallWait,
    TurnOverrides, WorkItem, WorkQueue, WorkingDir, WorkspacePayload, lane_head,
    re_exports::{ItemId, ToolCallId},
    select_runnable,
};

use crate::fixtures::{
    background, claim, commit_payload, config, device, enqueue_commit, enqueue_title, enqueue_turn,
    expect_err, item, master, parts_with, queue_of, queued_row, running_row, table, table_with,
    title_payload, turn_payload,
};

fn runnable(queue: &WorkQueue) -> Vec<ItemId> {
    queue
        .select_runnable(&[], &table(), &LaneLimits::default())
        .runnable_items()
        .collect()
}

fn tool_wait(n: u8, request: ResourceRequest) -> ToolCallWait {
    ToolCallWait {
        tool_call: ToolCallId::from_bytes([n; 16]),
        resources: ResourceSet::new([request]),
    }
}

fn finish(queue: &mut WorkQueue, id: u8) {
    let mutations = queue
        .finish(item(id), FinishOutcome::Succeeded, master())
        .unwrap();
    queue.apply(mutations);
}

#[test]
fn lane_runs_in_fifo_order_one_at_a_time() {
    let mut queue = queue_of(&[enqueue_turn("a"), enqueue_turn("b"), enqueue_turn("c")]);
    for id in 1..=3 {
        assert_eq!(runnable(&queue), [item(id)]);
        claim(&mut queue, id);
        assert_eq!(runnable(&queue), [], "lane concurrency is one");
        finish(&mut queue, id);
    }
    assert_eq!(runnable(&queue), []);
}

#[test]
fn claim_of_anything_but_the_head_of_a_free_lane_is_rejected_so_a_lane_never_reorders() {
    let mut queue = queue_of(&[enqueue_turn("a"), enqueue_turn("b")]);
    let not_head = ErrorKind::NotLaneHead { item: item(2) };
    assert_eq!(expect_err(queue.claim(item(2), master())), not_head);
    claim(&mut queue, 1);
    assert_eq!(expect_err(queue.claim(item(2), master())), not_head);
}

#[test]
fn blocked_head_is_not_overtaken_by_a_later_item_in_its_lane() {
    let queue = queue_of(&[enqueue_commit(), enqueue_commit()]);
    let mut busy = table();
    let _holding = busy
        .acquire_all(&ResourceSet::new([ResourceRequest::worktree_exclusive()]))
        .unwrap();
    let schedule = queue.select_runnable(&[], &busy, &LaneLimits::default());
    assert_eq!(schedule.runnable_items().count(), 0);
    assert_eq!(schedule.blocked().len(), 1);
    assert_eq!(
        schedule.blocked()[0].contender,
        Contender::Item {
            item: item(1),
            lane: Lane::Workspace
        }
    );
}

#[test]
fn a_later_item_becomes_the_head_only_through_an_explicit_edit() {
    let mut queue = queue_of(&[enqueue_turn("a"), enqueue_turn("b")]);
    assert_eq!(runnable(&queue), [item(1)]);
    let mutations = queue
        .edit(
            &EditCommand::Move {
                item: item(2),
                expected: ItemRevision::INITIAL,
                to: MoveTo::Head,
            },
            device(),
        )
        .unwrap();
    queue.apply(mutations);
    assert_eq!(runnable(&queue), [item(2)]);
}

#[test]
fn lanes_run_side_by_side_in_priority_order() {
    let queue = queue_of(&[enqueue_title("title"), enqueue_commit(), enqueue_turn("a")]);
    assert_eq!(runnable(&queue), [item(3), item(2), item(1)]);
}

#[test]
fn turn_admits_without_the_worktree_while_a_workspace_item_holds_it() {
    let mut queue = queue_of(&[enqueue_commit(), enqueue_turn("a")]);
    claim(&mut queue, 1);
    let mut busy = table();
    let _holding = busy
        .acquire_all(queue.item(item(1)).unwrap().resources())
        .unwrap();
    let schedule = queue.select_runnable(&[], &busy, &LaneLimits::default());
    assert_eq!(schedule.runnable_items().collect::<Vec<_>>(), [item(2)]);
}

#[test]
fn turn_tool_call_beats_a_workspace_item_for_the_worktree() {
    let queue = queue_of(&[enqueue_commit()]);
    let wait = tool_wait(1, ResourceRequest::worktree_exclusive());
    let schedule = queue.select_runnable(&[wait], &table(), &LaneLimits::default());
    assert_eq!(schedule.grants().len(), 1);
    assert_eq!(
        schedule.grants()[0].contender,
        Contender::ToolCall(ToolCallId::from_bytes([1; 16]))
    );
    assert_eq!(schedule.runnable_items().count(), 0);
    assert_eq!(
        schedule.blocked()[0].on,
        BlockedOn::Resource(Resource::Worktree)
    );
}

fn background_needing_worktree() -> WorkItem {
    let resources = ResourceSet::new([
        ResourceRequest::worktree_exclusive(),
        ResourceRequest::session_active(),
    ]);
    WorkItem::try_from(parts_with(
        9,
        background("index"),
        title_payload(),
        1,
        resources,
    ))
    .unwrap()
}

#[test]
fn workspace_item_beats_a_background_item_for_the_worktree() {
    let rows = vec![
        background_needing_worktree(),
        queued_row(2, Lane::Workspace, commit_payload(), 1),
    ];
    let schedule = select_runnable(&rows, &[], &table(), &LaneLimits::default());
    assert_eq!(schedule.runnable_items().collect::<Vec<_>>(), [item(2)]);
    assert_eq!(
        schedule.blocked()[0].contender,
        Contender::Item {
            item: item(9),
            lane: background("index")
        }
    );
}

#[test]
fn blocked_writer_closes_the_worktree_to_later_readers() {
    let mut busy = table();
    let _reader = busy
        .acquire_all(&ResourceSet::new([ResourceRequest::worktree_shared()]))
        .unwrap();
    let waits = [
        tool_wait(1, ResourceRequest::worktree_exclusive()),
        tool_wait(2, ResourceRequest::worktree_shared()),
    ];
    let schedule = select_runnable([], &waits, &busy, &LaneLimits::default());
    assert!(schedule.grants().is_empty(), "no reader overtakes a writer");
    assert_eq!(schedule.blocked().len(), 2);
}

#[test]
fn no_session_active_slot_admits_nothing_and_holds_nothing() {
    let queue = queue_of(&[enqueue_turn("a"), enqueue_commit(), enqueue_title("title")]);
    let empty = table_with(8, 4, 0);
    let schedule = queue.select_runnable(&[], &empty, &LaneLimits::default());
    assert!(schedule.grants().is_empty());
    assert_eq!(schedule.blocked().len(), 3);
    assert_eq!(
        schedule.blocked()[1].on,
        BlockedOn::Resource(Resource::SessionActive),
        "the commit blocks on session-active and keeps no worktree"
    );
}

#[test]
fn execute_is_blocked_whole_when_no_process_slot_is_free() {
    let execute = ItemPayload::Workspace(WorkspacePayload::Execute(ExecuteCommand {
        argv: Argv::new(vec!["ls".to_owned()]).unwrap(),
        cwd: WorkingDir::new("").unwrap(),
        timeout: ExecuteTimeout::from_millis(1000).unwrap(),
    }));
    let command = EnqueueCommand::new(
        Lane::Workspace,
        execute,
        TurnOverrides::default(),
        Delivery::NextTurn,
    )
    .unwrap();
    let queue = queue_of(&[command]);
    let none = table_with(0, 4, 16);
    let schedule = queue.select_runnable(&[], &none, &LaneLimits::default());
    assert_eq!(
        schedule.blocked()[0].on,
        BlockedOn::Resource(Resource::Process)
    );
    assert_eq!(runnable(&queue), [item(1)]);
}

#[test]
fn grants_of_one_pass_fit_the_table_together() {
    let queue = queue_of(&[enqueue_turn("a"), enqueue_commit(), enqueue_title("title")]);
    let mut live = table_with(8, 4, 1);
    let schedule = queue.select_runnable(&[], &live, &LaneLimits::default());
    assert_eq!(schedule.grants().len(), 3);
    for grant in schedule.grants() {
        assert!(live.acquire_all(&grant.resources).is_ok());
    }
}

#[test]
fn scheduling_does_not_change_the_callers_table() {
    let queue = queue_of(&[enqueue_commit()]);
    let live = table();
    let before = live.clone();
    queue.select_runnable(&[], &live, &LaneLimits::default());
    assert_eq!(live, before);
}

#[test]
fn background_lanes_run_per_key_up_to_the_session_bound() {
    let mut queue = queue_of(&[
        enqueue_title("a"),
        enqueue_title("a"),
        enqueue_title("b"),
        enqueue_title("c"),
    ]);
    let limits = LaneLimits {
        max_background_per_session: 2,
    };
    let schedule = queue.select_runnable(&[], &table(), &limits);
    assert_eq!(
        schedule.runnable_items().collect::<Vec<_>>(),
        [item(1), item(3)]
    );
    assert_eq!(schedule.blocked()[0].on, BlockedOn::BackgroundLimit);

    claim(&mut queue, 1);
    let schedule = queue.select_runnable(&[], &table(), &limits);
    assert_eq!(schedule.runnable_items().collect::<Vec<_>>(), [item(3)]);
}

#[test]
fn background_item_never_blocks_a_turn() {
    let mut queue = queue_of(&[enqueue_title("a"), enqueue_turn("x")]);
    claim(&mut queue, 1);
    assert_eq!(runnable(&queue), [item(2)]);
}

#[test]
fn stop_leaves_the_items_behind_it_runnable_once_the_turn_drains() {
    let mut queue = queue_of(&[enqueue_turn("a"), enqueue_turn("b")]);
    claim(&mut queue, 1);
    let stop = queue
        .plan_stop(item(50), StopScope::RunningTurn, device())
        .unwrap();
    queue.apply(stop.into_mutations());
    assert_eq!(runnable(&queue), [], "a stopping item occupies its lane");
    let finished = queue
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
    queue.apply(finished);
    assert_eq!(runnable(&queue), [item(2)]);
}

#[test]
fn pre_effect_failure_claims_and_finishes_in_one_plan() {
    let mut queue = queue_of(&[enqueue_turn("x"), enqueue_turn("y")]);
    let mutations = queue
        .claim_and_finish(
            item(1),
            FinishOutcome::Failed {
                class: FailureClass::NoProfile,
                message: None,
            },
            master(),
        )
        .unwrap();
    let states: Vec<_> = mutations.iter().map(|m| m.item().state().kind()).collect();
    assert_eq!(states, [StateKind::Running, StateKind::Failed]);
    queue.apply(mutations);
    assert_eq!(runnable(&queue), [item(2)]);
}

#[test]
fn claim_and_finish_rejects_a_stopped_outcome_because_nothing_requested_a_stop() {
    let queue = queue_of(&[enqueue_turn("x")]);
    let result = queue.claim_and_finish(
        item(1),
        FinishOutcome::Stopped {
            by: EndedBy {
                actor: master().by,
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
fn lane_head_is_the_lowest_queued_position() {
    let queue = queue_of(&[enqueue_turn("a"), enqueue_turn("b")]);
    let head = lane_head(queue.items(), &Lane::Turn).unwrap();
    assert_eq!(head.id(), item(1));
    assert!(lane_head(queue.items(), &Lane::Workspace).is_none());
}

#[test]
fn restored_running_lane_stays_occupied() {
    let rows = vec![
        running_row(1, Lane::Turn, turn_payload("a"), 1),
        queued_row(2, Lane::Turn, turn_payload("b"), 2),
    ];
    let queue = WorkQueue::restore(config(), rows).unwrap();
    assert_eq!(runnable(&queue), []);
}
