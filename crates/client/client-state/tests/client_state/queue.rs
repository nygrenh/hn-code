//! Queue feed projection, reply reconciliation and the optimistic overlay.

use std::time::Duration;

use hn_code_client_state::TransportEvent;
use hn_code_client_state::view::{
    ClientEvent, Delivery, Fetch, Intent, IntentFailure, IntentStatus, ItemState as ViewState,
    LaneKind, Mutation, OutboxState, QueueEntry, QueueMove, RemoteSource, SyncState, TurnOverrides,
};
use protocol::{
    ClientBody, ItemState, MoveTo, QueueChange, ResetReason, ServerBody, SubscriptionReset,
};

use crate::common::{Harness, events, qsession, sends, statuses};
use crate::fixtures::{
    changes, edited, enqueued, item, item_id, request, snapshot, workspace_item,
};

fn order(harness: &Harness) -> Vec<u8> {
    harness
        .queue()
        .lane(LaneKind::Turn, None)
        .map(|lane| {
            lane.entries
                .iter()
                .filter_map(QueueEntry::item)
                .map(|item| item.id.id().into_bytes()[0])
                .collect()
        })
        .unwrap_or_default()
}

fn queued_three() -> (Harness, protocol::SubId) {
    let mut harness = Harness::ready();
    let sub = harness.open_queue();
    harness.push(
        sub,
        snapshot(
            vec![
                item(1, 100, ItemState::QUEUED, 1),
                item(2, 200, ItemState::QUEUED, 1),
                item(3, 300, ItemState::QUEUED, 1),
            ],
            10,
        ),
    );
    harness.push(sub, ServerBody::Live(protocol::Live { next: 11 }));
    (harness, sub)
}

#[test]
fn snapshot_then_changes_build_lanes_by_position() {
    let (mut harness, sub) = queued_three();
    let view = harness.queue();
    assert!(view.loaded);
    assert_eq!(view.sync, SyncState::Live);
    assert_eq!(view.change_seq, 10);
    assert_eq!(order(&harness), [1, 2, 3]);
    let effects = harness.push(
        sub,
        changes(vec![
            (11, QueueChange::Upsert(item(2, 50, ItemState::QUEUED, 2))),
            (12, QueueChange::Upsert(item(1, 60, ItemState::QUEUED, 2))),
            (13, QueueChange::Removed(item_id(3))),
        ]),
    );
    assert!(events(&effects).contains(&&ClientEvent::QueueChanged {
        session: qsession()
    }));
    assert_eq!(order(&harness), [2, 1]);
    assert_eq!(harness.queue().change_seq, 13);
}

#[test]
fn changes_at_or_below_the_cursor_are_skipped() {
    let (mut harness, sub) = queued_three();
    harness.push(sub, changes(vec![(9, QueueChange::Removed(item_id(1)))]));
    assert_eq!(order(&harness), [1, 2, 3]);
}

#[test]
fn reconnect_resubscribes_from_the_cursor_and_a_below_floor_snapshot_replaces_everything() {
    let (mut harness, _) = queued_three();
    let session = qsession();
    assert_eq!(harness.state.queue_remote(session).fetch, Fetch::Idle);
    harness.transport(TransportEvent::Closed);
    assert_eq!(harness.queue().sync, SyncState::Detached);
    let stale = harness.state.queue_remote(session);
    assert_eq!(stale.fetch, Fetch::Failed(IntentFailure::ConnectionLost));
    assert_eq!(stale.source, RemoteSource::Cache);
    assert!(stale.value.unwrap().loaded);
    harness.advance(Duration::from_secs(60));
    let effects = harness.connect_ready();
    let refreshing = harness.state.queue_remote(session);
    assert_eq!(refreshing.fetch, Fetch::InFlight);
    assert_eq!(refreshing.source, RemoteSource::Cache);
    assert!(refreshing.value.unwrap().loaded);
    let (_, body) = request(&effects, |body| {
        matches!(body, ClientBody::SubscribeQueue(_))
    });
    let ClientBody::SubscribeQueue(subscribe) = body else {
        panic!("matched above");
    };
    assert_eq!(subscribe.from.map(|cursor| cursor.change_seq), Some(10));
    assert_eq!(subscribe.include_terminal, 8);
    let sub = harness.answer_queue_subscribe(&effects);
    // The cursor fell below the master's retained changes: it answers with a snapshot.
    harness.push(sub, snapshot(vec![item(4, 0, ItemState::QUEUED, 1)], 900));
    assert_eq!(order(&harness), [4], "stale rows are gone");
    assert_eq!(harness.queue().change_seq, 900);
}

#[test]
fn resync_required_reset_asks_for_a_fresh_snapshot() {
    let (mut harness, sub) = queued_three();
    let effects = harness.push(
        sub,
        ServerBody::SubscriptionReset(SubscriptionReset {
            reason: ResetReason::RESYNC_REQUIRED,
            resume_from: 0,
        }),
    );
    let mut effects = effects;
    effects.extend(harness.advance(Duration::from_millis(1)));
    let (_, body) = request(&effects, |body| {
        matches!(body, ClientBody::SubscribeQueue(_))
    });
    let ClientBody::SubscribeQueue(subscribe) = body else {
        panic!("matched above");
    };
    assert_eq!(subscribe.from, None);
}

#[test]
fn reply_ahead_of_the_feed_shows_at_once_and_an_older_feed_row_does_not_regress_it() {
    let (mut harness, sub) = queued_three();
    let (id, effects) = harness.mutate(Mutation::MoveQueueItem {
        session: qsession(),
        item: item_id(3),
        expected_revision: 1,
        to: QueueMove::Head,
    });
    let (corr, body) = request(&effects, |body| {
        matches!(body, ClientBody::MoveQueueItem(_))
    });
    let ClientBody::MoveQueueItem(moved) = body else {
        panic!("matched above");
    };
    assert_eq!(moved.expected_revision, 1);
    assert_eq!(moved.to, MoveTo::Head);
    let effects = harness.reply(corr, edited(item(3, 50, ItemState::QUEUED, 2), 12));
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Completed(
            hn_code_client_state::view::IntentReply::QueueItemEdited(..)
        )]
    ));
    assert_eq!(order(&harness)[0], 3);
    // The feed's older change for the same item arrives after the reply.
    harness.push(
        sub,
        changes(vec![(
            11,
            QueueChange::Upsert(item(3, 300, ItemState::QUEUED, 1)),
        )]),
    );
    assert_eq!(harness.queue().row(item_id(3)).unwrap().item.revision, 2);
    // Its own change then confirms the same row.
    harness.push(
        sub,
        changes(vec![(
            12,
            QueueChange::Upsert(item(3, 50, ItemState::QUEUED, 2)),
        )]),
    );
    assert_eq!(order(&harness)[0], 3);
}

#[test]
fn reply_behind_the_feed_is_ignored() {
    let (mut harness, sub) = queued_three();
    let (_, effects) = harness.mutate(Mutation::CancelQueueItem {
        session: qsession(),
        item: item_id(1),
        expected_revision: None,
    });
    let (corr, _) = request(&effects, |body| {
        matches!(body, ClientBody::CancelQueueItem(_))
    });
    harness.push(
        sub,
        changes(vec![
            (11, QueueChange::Upsert(item(1, 0, ItemState::CANCELLED, 2))),
            (12, QueueChange::Removed(item_id(1))),
        ]),
    );
    harness.reply(corr, edited(item(1, 0, ItemState::CANCELLED, 2), 11));
    assert!(
        harness.queue().row(item_id(1)).is_none(),
        "the removal stands"
    );
}

#[test]
fn pending_edits_are_overlaid_until_confirmed() {
    let (mut harness, _) = queued_three();
    let (move_id, _) = harness.mutate(Mutation::MoveQueueItem {
        session: qsession(),
        item: item_id(1),
        expected_revision: 1,
        to: QueueMove::After(item_id(3)),
    });
    let (options_id, _) = harness.mutate(Mutation::SetQueueItemOptions {
        session: qsession(),
        item: item_id(2),
        expected_revision: 1,
        delivery: Some(Delivery::Steer),
        overrides: None,
    });
    let (cancel_id, _) = harness.mutate(Mutation::CancelQueueItem {
        session: qsession(),
        item: item_id(3),
        expected_revision: Some(1),
    });
    assert_eq!(order(&harness), [2, 3, 1]);
    let view = harness.queue();
    let steer = view.row(item_id(2)).unwrap();
    assert_eq!(steer.item.delivery, Some(Delivery::Steer));
    assert_eq!(steer.pending, [options_id]);
    let cancelled = view.row(item_id(3)).unwrap();
    assert_eq!(cancelled.item.state, ViewState::Cancelled);
    assert_eq!(cancelled.pending, [cancel_id]);
    assert_eq!(view.row(item_id(1)).unwrap().pending, [move_id]);
    assert!(!view.row(item_id(1)).unwrap().is_settled());
}

#[test]
fn new_items_show_as_provisional_rows_at_their_lane_tail() {
    let (mut harness, _) = queued_three();
    harness.transport(TransportEvent::Closed);
    let (send, _) = harness.mutate(Mutation::SendTurn {
        session: qsession(),
        markdown: String::from("next please"),
        overrides: TurnOverrides::default(),
        delivery: Delivery::NextTurn,
    });
    let (execute, _) = harness.mutate(Mutation::Execute {
        session: qsession(),
        argv: vec![String::from("cargo"), String::from("test")],
        cwd: String::new(),
        timeout_s: 60,
    });
    let view = harness.queue();
    let turn = view.lane(LaneKind::Turn, None).unwrap();
    let QueueEntry::Provisional(last) = turn.entries.last().unwrap() else {
        panic!("provisional tail");
    };
    assert_eq!(last.intent, send);
    assert_eq!(last.preview, "next please");
    assert_eq!(last.state, OutboxState::Pending);
    let workspace = view.lane(LaneKind::Workspace, None).unwrap();
    let QueueEntry::Provisional(run) = &workspace.entries[0] else {
        panic!("provisional execute");
    };
    assert_eq!(run.intent, execute);
    assert_eq!(run.preview, "cargo test");
}

#[test]
fn confirmed_item_replaces_its_provisional_row() {
    let (mut harness, _) = queued_three();
    let (_, effects) = harness.mutate(Mutation::SendTurn {
        session: qsession(),
        markdown: String::from("hi"),
        overrides: TurnOverrides::default(),
        delivery: Delivery::NextTurn,
    });
    let (corr, _) = request(&effects, |body| matches!(body, ClientBody::EnqueueTurn(_)));
    harness.reply(corr, enqueued(item(9, 400, ItemState::QUEUED, 1), 11));
    let lane = harness.queue().lane(LaneKind::Turn, None).cloned().unwrap();
    assert!(
        lane.entries
            .iter()
            .all(|entry| matches!(entry, QueueEntry::Item(_)))
    );
    assert_eq!(order(&harness), [1, 2, 3, 9]);
}

#[test]
fn move_across_lanes_or_onto_itself_is_refused_locally() {
    let (mut harness, sub) = queued_three();
    harness.push(
        sub,
        changes(vec![(11, QueueChange::Upsert(workspace_item(7, 0)))]),
    );
    for to in [QueueMove::Before(item_id(7)), QueueMove::After(item_id(1))] {
        let (id, effects) = harness.mutate(Mutation::MoveQueueItem {
            session: qsession(),
            item: item_id(1),
            expected_revision: 1,
            to,
        });
        assert_eq!(
            statuses(&effects, id),
            [&IntentStatus::Failed(IntentFailure::InvalidRequest {
                field: String::from("to")
            })]
        );
        assert!(sends(&effects).is_empty());
    }
}

#[test]
fn closing_the_queue_unsubscribes_and_forgets_it() {
    let (mut harness, sub) = queued_three();
    let (_, effects) = harness.intent(Intent::CloseQueue(qsession()));
    let (_, body) = request(&effects, |body| matches!(body, ClientBody::Unsubscribe(_)));
    assert!(matches!(body, ClientBody::Unsubscribe(unsubscribe) if unsubscribe.target_sub == sub));
    assert!(harness.state.queue(qsession()).is_none());
}

#[test]
fn list_queue_is_a_one_shot_read() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Read(
        hn_code_client_state::view::ReadRequest::ListQueue {
            session: qsession(),
            include_terminal: 4,
        },
    ));
    let (corr, _) = request(&effects, |body| matches!(body, ClientBody::ListQueue(_)));
    let effects = harness.reply(
        corr,
        ServerBody::QueuePage(protocol::QueuePage {
            items: vec![item(1, 0, ItemState::QUEUED, 1)],
            queue_change_seq: 5,
            page: protocol::Page::More,
        }),
    );
    let found = statuses(&effects, id);
    let [
        IntentStatus::Completed(hn_code_client_state::view::IntentReply::Queue {
            items,
            change_seq: 5,
            complete: false,
        }),
    ] = found.as_slice()
    else {
        panic!("queue page, got {found:?}");
    };
    assert_eq!(items.len(), 1);
}

#[test]
fn successful_queue_replay_retains_ready_snapshot_after_the_feed_ends() {
    let mut harness = Harness::ready();
    let sub = harness.open_queue();
    harness.push(sub, snapshot(vec![item(1, 100, ItemState::QUEUED, 1)], 3));
    assert_eq!(
        harness.state.queue_remote(qsession()).fetch,
        Fetch::InFlight
    );

    harness.push(
        sub,
        ServerBody::SubscriptionEnded(protocol::SubscriptionEnded {
            reason: protocol::EndReason::REPLAY_COMPLETE,
        }),
    );
    let remote = harness.state.queue_remote(qsession());
    assert_eq!(remote.fetch, Fetch::Idle);
    assert_eq!(remote.source, RemoteSource::Live);
    let queue = remote.value.unwrap();
    assert!(queue.loaded);
    assert_eq!(queue.sync, SyncState::Detached);
    assert!(queue.row(item_id(1)).is_some());
}
