//! The queue pane: subscription follows selection, actions send the shown
//! revision, conflicts are answered once, row keys are durable.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{ItemId, SessionId, Timestamp};
use client_state::view::{
    Actor, ClientEvent, ConflictResolution, Delivery, Intent, IntentFailure, IntentId,
    IntentStatus, ItemKind, ItemState, LaneKind, Mutation, OutboxPersistence, OutboxState,
    ProvisionalItem, Q, QueueEntry, QueueItemRow, QueueLane, QueueMove, QueueView, RpcCode,
    RpcFailure, RpcFailureDetail, SyncState, WorkItemView,
};

use crate::app::{App, Message};
use crate::queue::{self, QueueKey, QueueMsg, RECENT_FINISHED, Row, Shown, Target};

use super::{connected, live_app};

mod detail;
mod edit;
mod unsaved;

fn item_id(n: u8) -> ItemId {
    ItemId::from_bytes([n; 16])
}

pub(in crate::tests) fn item(
    session: Q<SessionId>,
    n: u8,
    state: ItemState,
    revision: u32,
) -> WorkItemView {
    let at = Timestamp::from_unix_millis(i64::from(n) * 1_000).unwrap();
    WorkItemView {
        id: Q::new(session.master(), item_id(n)),
        lane: LaneKind::Turn,
        lane_key: None,
        kind: ItemKind::Turn,
        position: u32::from(n),
        state,
        failure_class: None,
        effects: None,
        outcome_message: None,
        ended_by: None,
        revision,
        delivery: Some(Delivery::NextTurn),
        overrides: None,
        preview: format!("message {n}"),
        turn: None,
        retry_of: None,
        submitted_by: Actor::Master,
        submitted_at: at,
        last_edited_by: None,
        updated_at: at,
    }
}

pub(in crate::tests) fn entry(item: WorkItemView) -> QueueEntry {
    QueueEntry::Item(Box::new(QueueItemRow {
        item,
        pending: Vec::new(),
        conflicts: Vec::new(),
    }))
}

pub(in crate::tests) fn queue_view(session: Q<SessionId>, entries: Vec<QueueEntry>) -> QueueView {
    QueueView {
        session,
        loaded: true,
        sync: SyncState::Live,
        change_seq: 1,
        lanes: vec![QueueLane {
            kind: LaneKind::Turn,
            key: None,
            entries,
        }],
    }
}

/// A queue whose one message is to join the running turn.
pub(in crate::tests) fn steering(session: Q<SessionId>) -> QueueView {
    let mut waiting = item(session, 1, ItemState::Queued, 1);
    waiting.delivery = Some(Delivery::Steer);
    queue_view(session, vec![entry(waiting)])
}

/// Three queued turns, revisions 3, 5 and 1.
fn three(session: Q<SessionId>) -> QueueView {
    queue_view(
        session,
        vec![
            entry(item(session, 1, ItemState::Queued, 3)),
            entry(item(session, 2, ItemState::Queued, 5)),
            entry(item(session, 3, ItemState::Queued, 1)),
        ],
    )
}

/// Publishes `view` as the active session's queue.
pub(in crate::tests) fn show(app: &mut App, view: QueueView) {
    let mut model = (*app.model).clone();
    model.queues.insert(view.session, Arc::new(view));
    drop(app.update(Message::Snapshot(Arc::new(model))));
}

/// A connected shell showing `view` for the active session.
fn with_queue(make: impl FnOnce(Q<SessionId>) -> QueueView) -> (App, Arc<super::Recorder>) {
    let (mut app, recorder) = connected();
    let session = app.active.unwrap();
    show(&mut app, make(session));
    recorder.take();
    (app, recorder)
}

/// The rows shown for the active session, lane by lane.
fn rows(app: &App) -> Vec<Row<'_>> {
    let view = app.model.queue(app.active.unwrap()).unwrap();
    queue::lanes(view)
        .into_iter()
        .flat_map(|lane| lane.rows)
        .collect()
}

fn target(app: &App, n: u8) -> Target {
    let session = app.active.unwrap();
    let row = rows(app)
        .into_iter()
        .find(|r| r.item.map(|i| *i.id()) == Some(item_id(n)))
        .unwrap();
    Target {
        session,
        item: item_id(n),
        revision: row.revision,
    }
}

fn act(app: &mut App, message: QueueMsg) {
    drop(app.update(Message::Queue(message)));
}

fn confirm(app: &mut App) {
    let owner = app.layers.focus_key().unwrap();
    drop(app.update(Message::Confirm(crate::app::ConfirmMsg::Apply(owner))));
}

#[test]
fn connecting_opens_the_selected_sessions_queue_with_recent_finished_items() {
    let (mut app, recorder) = live_app(false);
    drop(app.update(Message::Snapshot(super::snapshot())));
    let session = app.active.unwrap();
    let opened: Vec<_> = recorder
        .take()
        .into_iter()
        .filter(|i| matches!(i, Intent::OpenQueue { .. }))
        .collect();
    assert_eq!(
        opened,
        vec![Intent::OpenQueue {
            session,
            include_terminal: RECENT_FINISHED,
        }]
    );
    assert_eq!(app.queue.open, Some(session));
}

#[test]
fn selecting_another_session_closes_the_old_queue_and_opens_the_new_one() {
    let (mut app, recorder) = connected();
    let old = app.active.unwrap();
    let other = app.model.list.sessions[1].id;
    drop(app.update(Message::SelectSession(other)));
    let queue: Vec<_> = recorder
        .take()
        .into_iter()
        .filter(|i| matches!(i, Intent::OpenQueue { .. } | Intent::CloseQueue(_)))
        .collect();
    assert_eq!(
        queue,
        vec![
            Intent::CloseQueue(old),
            Intent::OpenQueue {
                session: other,
                include_terminal: RECENT_FINISHED,
            }
        ]
    );
    drop(app.update(Message::SelectSession(other)));
    drop(app.update(Message::Noop));
    assert!(recorder.take().is_empty(), "the same queue is not reopened");
}

#[test]
fn a_stopped_runtime_forgets_the_followed_queue_without_sending() {
    let (mut app, recorder) = connected();
    drop(app.update(Message::RuntimeStopped));
    assert_eq!(app.queue.open, None);
    assert!(recorder.take().is_empty());
}

#[test]
fn a_refused_queue_open_is_shown_once_and_not_retried_every_message() {
    let (mut app, _recorder) = connected();
    app.sink = Some(Arc::new(super::Recorder {
        fail: true,
        ..super::Recorder::default()
    }));
    app.queue.open = None;
    app.queue_sync();
    assert_eq!(app.queue.open, None);
    assert!(app.feedback.is_empty(), "no card");
    app.workbench.focus(crate::dock::Pane::Queue);
    assert!(crate::tests::shows(&app, "The queue could not be opened"));
    assert!(crate::tests::shows(&app, "Try again"));
    drop(app.update(Message::Noop));
    assert!(
        app.queue.problem.is_some(),
        "the refused open is not resubmitted"
    );
}

#[test]
fn failed_queue_refresh_and_change_show_in_the_pane_without_a_card() {
    let (mut app, _recorder) = with_queue(three);
    let t = target(&app, 1);
    app.sink = Some(Arc::new(super::Recorder {
        fail: true,
        ..super::Recorder::default()
    }));
    app.workbench.focus(crate::dock::Pane::Queue);
    act(&mut app, QueueMsg::Refresh);
    assert!(app.feedback.is_empty(), "no card");
    assert!(crate::tests::shows(
        &app,
        "The queue could not be refreshed"
    ));
    act(&mut app, QueueMsg::Steer(t, Delivery::Steer));
    assert!(app.feedback.is_empty(), "no card");
    let title = app.queue.problem.as_ref().expect("a problem").title;
    assert!(crate::tests::shows(&app, title), "{title}");
}

#[test]
fn queued_rows_offer_moves_to_their_queued_neighbours() {
    let (app, _recorder) = with_queue(three);
    let shown = rows(&app);
    assert_eq!(shown[0].up, None);
    assert_eq!(shown[0].down, Some(item_id(2)));
    assert_eq!(shown[1].up, Some(item_id(1)));
    assert_eq!(shown[1].down, Some(item_id(3)));
    assert_eq!(shown[2].down, None);
}

#[test]
fn move_up_sends_the_shown_revision_before_the_previous_item() {
    let (mut app, recorder) = with_queue(three);
    let session = app.active.unwrap();
    let t = target(&app, 2);
    let anchor = rows(&app)[1].up.unwrap();
    act(&mut app, QueueMsg::Move(t, QueueMove::Before(anchor)));
    assert_eq!(
        recorder.take(),
        vec![Intent::Mutate(Mutation::MoveQueueItem {
            session,
            item: item_id(2),
            expected_revision: 5,
            to: QueueMove::Before(item_id(1)),
        })]
    );
}

#[test]
fn move_down_sends_the_shown_revision_after_the_next_item() {
    let (mut app, recorder) = with_queue(three);
    let session = app.active.unwrap();
    let t = target(&app, 1);
    act(&mut app, QueueMsg::Move(t, QueueMove::After(item_id(2))));
    assert_eq!(
        recorder.take(),
        vec![Intent::Mutate(Mutation::MoveQueueItem {
            session,
            item: item_id(1),
            expected_revision: 3,
            to: QueueMove::After(item_id(2)),
        })]
    );
}

#[test]
fn steer_toggle_sets_only_the_delivery_at_the_shown_revision() {
    let (mut app, recorder) = with_queue(three);
    let session = app.active.unwrap();
    assert!(rows(&app)[2].can_steer);
    let t = target(&app, 3);
    act(&mut app, QueueMsg::Steer(t, Delivery::Steer));
    assert_eq!(
        recorder.take(),
        vec![Intent::Mutate(Mutation::SetQueueItemOptions {
            session,
            item: item_id(3),
            expected_revision: 1,
            delivery: Some(Delivery::Steer),
            overrides: None,
        })]
    );
}

#[test]
fn cancel_is_revision_checked() {
    let (mut app, recorder) = with_queue(three);
    let session = app.active.unwrap();
    let t = target(&app, 2);
    act(&mut app, QueueMsg::Cancel(t));
    assert!(recorder.take().is_empty());
    confirm(&mut app);
    assert_eq!(
        recorder.take(),
        vec![Intent::Mutate(Mutation::CancelQueueItem {
            session,
            item: item_id(2),
            expected_revision: Some(5),
        })]
    );
}

#[test]
fn cancel_does_not_apply_to_a_different_prompt_or_changed_revision() {
    let (mut app, recorder) = with_queue(three);
    let session = app.active.unwrap();
    let t = target(&app, 2);
    act(&mut app, QueueMsg::Cancel(t));
    let stale = app.layers.focus_key().unwrap();
    drop(app.update(Message::Confirm(crate::app::ConfirmMsg::KeepEditing(stale))));
    act(&mut app, QueueMsg::Cancel(t));
    drop(app.update(Message::Confirm(crate::app::ConfirmMsg::Apply(stale))));
    assert!(app.layers.confirmation().is_some());
    assert!(recorder.take().is_empty());

    let mut changed = three(session);
    for entry in changed.lanes.iter_mut().flat_map(|lane| &mut lane.entries) {
        if let QueueEntry::Item(row) = entry
            && *row.item.id.id() == t.item
        {
            row.item.revision += 1;
        }
    }
    show(&mut app, changed);
    confirm(&mut app);
    assert!(recorder.take().is_empty());
}

#[test]
fn only_queued_turns_are_editable_cancellable_and_movable() {
    let (app, _recorder) = with_queue(|session| {
        queue_view(
            session,
            vec![
                entry(item(session, 1, ItemState::Running, 2)),
                entry(item(session, 2, ItemState::Queued, 1)),
                entry(item(session, 3, ItemState::Succeeded, 4)),
            ],
        )
    });
    let shown = rows(&app);
    assert!(!shown[0].can_edit && !shown[0].can_cancel && !shown[0].can_steer);
    assert_eq!(shown[1].up, None, "a running item is no move anchor");
    assert!(shown[1].can_edit && shown[1].can_cancel);
    assert!(!shown[2].can_retry, "a succeeded item is not retried");
}

#[test]
fn failed_interrupted_and_stopped_items_can_be_retried_once() {
    let (mut app, recorder) = with_queue(|session| {
        let mut retried = item(session, 4, ItemState::Failed, 1);
        retried.position = 0;
        let mut retry = item(session, 5, ItemState::Queued, 1);
        retry.retry_of = Some(item_id(4));
        queue_view(
            session,
            vec![
                entry(retry),
                entry(item(session, 1, ItemState::Failed, 2)),
                entry(item(session, 2, ItemState::Interrupted, 2)),
                entry(item(session, 3, ItemState::Stopped, 2)),
                entry(retried),
            ],
        )
    });
    let session = app.active.unwrap();
    let shown = rows(&app);
    assert!(shown[1].can_retry && shown[2].can_retry && shown[3].can_retry);
    assert!(
        !shown[4].can_retry,
        "an item with a retry is not retried again"
    );
    let t = target(&app, 1);
    act(&mut app, QueueMsg::Retry(t));
    assert_eq!(
        recorder.take(),
        vec![Intent::Mutate(Mutation::Retry {
            session,
            item: item_id(1),
            overrides: None,
        })]
    );
}

#[test]
fn provisional_rows_show_sending_and_allow_nothing() {
    let (app, _recorder) = with_queue(|session| {
        let provisional = QueueEntry::Provisional(ProvisionalItem {
            intent: IntentId::new(77),
            kind: Some(ItemKind::Turn),
            preview: "on its way".into(),
            delivery: Some(Delivery::Steer),
            overrides: None,
            retry_of: None,
            state: OutboxState::Sent,
            persistence: OutboxPersistence::Stored,
        });
        queue_view(session, vec![provisional])
    });
    let shown = rows(&app);
    assert_eq!(shown[0].key, QueueKey::Provisional(IntentId::new(77)));
    assert_eq!(shown[0].shown, Shown::Sending(OutboxState::Sent));
    assert!(!(shown[0].can_edit || shown[0].can_cancel || shown[0].can_steer));
    drop(app.view());
}

#[test]
fn row_keys_and_selection_follow_items_across_reorders_and_revisions() {
    let (mut app, _recorder) = with_queue(three);
    let session = app.active.unwrap();
    let before: Vec<_> = rows(&app).iter().map(|r| r.key).collect();
    let selected = Q::new(session.master(), item_id(3));
    act(&mut app, QueueMsg::Select(selected));
    let mut moved = three(session);
    moved.lanes[0].entries.rotate_right(1);
    if let QueueEntry::Item(row) = &mut moved.lanes[0].entries[0] {
        row.item.revision = 2;
        row.item.state = ItemState::Running;
    }
    show(&mut app, moved);
    let after: Vec<_> = rows(&app).iter().map(|r| r.key).collect();
    assert_eq!(after, vec![before[2], before[0], before[1]]);
    assert_eq!(before[2], QueueKey::Item(selected));
    assert_eq!(app.queue.selected, Some(selected));
    drop(app.view());
}

/// The active session's queue with item 2 holding a conflicted edit.
fn conflicted(session: Q<SessionId>) -> QueueView {
    let mut view = three(session);
    if let QueueEntry::Item(row) = &mut view.lanes[0].entries[1] {
        row.conflicts.push(IntentId::new(42));
    }
    view
}

#[test]
fn a_held_conflict_is_rebased_once() {
    let (mut app, recorder) = with_queue(conflicted);
    let master = app.active.unwrap().master();
    let view = app.model.queue(app.active.unwrap()).unwrap();
    let held: Vec<_> = queue::conflicts(view).iter().map(|c| c.intent).collect();
    assert_eq!(held, vec![IntentId::new(42)]);
    drop(app.view());
    let rebase = QueueMsg::Resolve {
        master,
        intent: IntentId::new(42),
        resolution: ConflictResolution::Rebase,
    };
    act(&mut app, rebase);
    assert_eq!(
        recorder.take(),
        vec![Intent::ResolveConflict {
            master,
            intent: IntentId::new(42),
            resolution: ConflictResolution::Rebase,
        }]
    );
    drop(app.view());
}

#[test]
fn a_held_conflict_can_be_discarded_and_settles_when_the_view_drops_it() {
    let (mut app, recorder) = with_queue(conflicted);
    let session = app.active.unwrap();
    let discard = QueueMsg::Resolve {
        master: session.master(),
        intent: IntentId::new(42),
        resolution: ConflictResolution::Discard,
    };
    act(&mut app, discard);
    assert!(recorder.take().is_empty());
    confirm(&mut app);
    assert_eq!(
        recorder.take(),
        vec![Intent::ResolveConflict {
            master: session.master(),
            intent: IntentId::new(42),
            resolution: ConflictResolution::Discard,
        }]
    );
    show(&mut app, three(session));
    assert!(queue::conflicts(app.model.queue(session).unwrap()).is_empty());
}

#[test]
fn a_failed_queue_change_is_shown_but_a_discarded_one_is_not() {
    let (mut app, recorder) = with_queue(three);
    let t = target(&app, 1);
    act(&mut app, QueueMsg::Cancel(t));
    confirm(&mut app);
    let t = target(&app, 2);
    act(&mut app, QueueMsg::Cancel(t));
    confirm(&mut app);
    let ids = recorder.take_ids();
    assert_eq!(ids.len(), 2);
    app.feedback.clear();
    drop(app.update(Message::Client(ClientEvent::Intent {
        id: ids[0].0,
        status: IntentStatus::Failed(IntentFailure::Discarded),
        action: None,
    })));
    assert!(app.feedback.is_empty());
    drop(app.update(Message::Client(ClientEvent::Intent {
        id: ids[1].0,
        status: IntentStatus::Failed(IntentFailure::MasterUnavailable),
        action: Some(Arc::new(client_state::view::IntentAction {
            target: client_state::view::Target::Queue(Q::new(t.session.master(), t.item)),
            kind: client_state::view::MutationKind::CancelQueueItem,
        })),
    })));
    assert!(
        app.latest_card_text()
            .as_deref()
            .unwrap()
            .starts_with("Item not cancelled")
    );
}

#[test]
fn queue_actions_without_a_runtime_send_nothing_and_say_why() {
    let (mut app, recorder) = with_queue(three);
    let t = target(&app, 1);
    app.sink = None;
    act(&mut app, QueueMsg::Cancel(t));
    assert!(recorder.take().is_empty());
    assert!(app.feedback.is_empty(), "no card");
    app.workbench.focus(crate::dock::Pane::Queue);
    assert!(crate::tests::shows(
        &app,
        "The queue is available when hn-code is connected"
    ));
}

fn control(session: Q<SessionId>, n: u8, state: ItemState) -> QueueEntry {
    let mut work = item(session, n, state, 1);
    work.lane = LaneKind::Control;
    work.kind = ItemKind::SetTitle;
    entry(work)
}

#[test]
fn finished_policy_changes_in_the_turn_lane_are_hidden() {
    let (app, _) = with_queue(|session| {
        let mut work = item(session, 8, ItemState::Succeeded, 1);
        work.kind = ItemKind::SetPolicy;
        queue_view(session, vec![entry(work)])
    });
    assert!(rows(&app).is_empty());
}

#[test]
fn finished_session_changes_are_hidden_but_failed_ones_stay() {
    let (app, _) = with_queue(|session| {
        let mut view = three(session);
        view.lanes.push(QueueLane {
            kind: LaneKind::Control,
            key: None,
            entries: vec![
                control(session, 8, ItemState::Succeeded),
                control(session, 9, ItemState::Failed),
            ],
        });
        view
    });
    let shown: Vec<_> = rows(&app).into_iter().filter_map(|r| r.item).collect();
    assert!(shown.iter().all(|id| *id.id() != item_id(8)));
    assert!(shown.iter().any(|id| *id.id() == item_id(9)));
}

#[test]
fn a_closed_queue_with_a_failed_item_shows_a_top_bar_badge() {
    let (mut app, _) = with_queue(|session| {
        queue_view(session, vec![entry(item(session, 1, ItemState::Failed, 1))])
    });
    assert!(!app.workbench.is_visible(crate::dock::Pane::Queue));
    assert!(app.pane_count(crate::dock::Pane::Queue).is_some());
    app.workbench.toggle(crate::dock::Pane::Queue);
    assert!(app.pane_count(crate::dock::Pane::Queue).is_none());
}

#[test]
fn rows_group_into_now_next_and_done() {
    use client_present::QueuePhase::{Done, Next, Now};
    let (app, _) = with_queue(|session| {
        queue_view(
            session,
            vec![
                entry(item(session, 1, ItemState::Succeeded, 1)),
                entry(item(session, 2, ItemState::Queued, 1)),
                entry(item(session, 3, ItemState::Running, 1)),
                entry(item(session, 4, ItemState::Failed, 1)),
            ],
        )
    });
    let view = app.model.queue(app.active.unwrap()).unwrap();
    let sections = queue::sections(view);
    let phases: Vec<_> = sections.iter().map(|s| s.phase).collect();
    assert_eq!(phases, [Now, Next, Done]);
    assert_eq!(sections[2].rows.len(), 2);
    assert_eq!(sections[0].title(), "Now");
}

#[test]
fn a_queued_follow_up_shows_above_the_composer_with_its_state() {
    let (mut app, _recorder) = with_queue(three);
    let session = app.active.unwrap();
    let shown = crate::conversation::pending::waiting(&app, session);
    assert_eq!(shown.len(), 3);
    assert_eq!(shown[0].text, "message 1");
    assert_eq!(shown[0].state, "Sends after the current response");
    drop(app.view());
    show(
        &mut app,
        queue_view(
            session,
            vec![entry(item(session, 1, ItemState::Running, 1))],
        ),
    );
    assert!(crate::conversation::pending::waiting(&app, session).is_empty());
}
