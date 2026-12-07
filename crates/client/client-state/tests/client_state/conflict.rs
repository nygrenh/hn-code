//! Outbox conflicts: rebase or discard, by policy or by the embedder; and
//! uncertain queue edits resent with the same key.

use hn_code_client_state::ClientConfig;
use hn_code_client_state::TransportEvent;
use hn_code_client_state::view::{
    ConflictPolicy, ConflictResolution, Delivery, Intent, IntentFailure, IntentReply, IntentStatus,
    MAX_AUTO_REBASES, Mutation, OutboxState, PreconditionView, QueueMove, Replayed,
    RpcFailureDetail, TurnOverrides,
};
use protocol::{ClientBody, ItemState, ItemStateW, PreconditionCurrent};

use crate::common::{Harness, master, qsession, statuses};
use crate::fixtures::{edited, item, item_id, precondition, request, snapshot};

fn move_one() -> Mutation {
    Mutation::MoveQueueItem {
        session: qsession(),
        item: item_id(1),
        expected_revision: 1,
        to: QueueMove::Tail,
    }
}

fn stale(revision: u32) -> protocol::ServerBody {
    precondition(&PreconditionCurrent::Revision(revision))
}

fn moves(
    effects: &[hn_code_client_state::Effect],
) -> Vec<(protocol::Corr, protocol::MoveQueueItem)> {
    crate::fixtures::requests(effects)
        .into_iter()
        .filter_map(|(corr, body)| match body {
            ClientBody::MoveQueueItem(body) => Some((corr, *body)),
            _ => None,
        })
        .collect()
}

fn with_policy(policy: ConflictPolicy) -> Harness {
    let mut harness = Harness::with_config(ClientConfig {
        conflict_policy: policy,
        ..ClientConfig::default()
    });
    harness.add_master(None);
    harness.connect_ready();
    harness
}

#[test]
fn stale_revision_is_held_and_shown_as_a_conflict() {
    let mut harness = Harness::ready();
    let sub = harness.open_queue();
    harness.push(sub, snapshot(vec![item(1, 100, ItemState::QUEUED, 1)], 3));
    let (id, effects) = harness.mutate(move_one());
    let (corr, _) = moves(&effects)[0];
    let effects = harness.reply(corr, stale(4));
    let found = statuses(&effects, id);
    let [IntentStatus::Conflict(failure)] = found.as_slice() else {
        panic!("conflict, got {found:?}");
    };
    assert_eq!(
        failure.detail,
        RpcFailureDetail::Precondition(PreconditionView::Revision(4))
    );
    let rows = harness.state.outbox(master());
    assert_eq!(rows[0].state, OutboxState::Conflict);
    assert_eq!(rows[0].item, Some(item_id(1)));
    assert!(rows[0].conflict.is_some());
    let row = harness.queue().row(item_id(1)).cloned().unwrap();
    assert_eq!(row.conflicts, [id], "shown authoritative, flagged");
    assert!(row.pending.is_empty());
}

#[test]
fn rebase_reissues_against_the_current_revision_with_a_new_key() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.mutate(move_one());
    let (corr, first) = moves(&effects)[0];
    harness.reply(corr, stale(4));
    let (resolve, effects) = harness.intent(Intent::ResolveConflict {
        master: master(),
        intent: id,
        resolution: ConflictResolution::Rebase,
    });
    assert_eq!(
        statuses(&effects, resolve),
        [&IntentStatus::Completed(IntentReply::Done)]
    );
    assert_eq!(statuses(&effects, id), [&IntentStatus::Queued]);
    let (corr, second) = moves(&effects)[0];
    assert_eq!(second.expected_revision, 4);
    assert_ne!(second.idempotency_key, first.idempotency_key);
    let effects = harness.reply(corr, edited(item(1, 900, ItemState::QUEUED, 5), 9));
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Completed(IntentReply::QueueItemEdited(
            _,
            Replayed::No
        ))]
    ));
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn rebase_uses_a_newer_projected_revision_than_the_error_reported() {
    let mut harness = Harness::ready();
    let sub = harness.open_queue();
    harness.push(sub, snapshot(vec![item(1, 100, ItemState::QUEUED, 7)], 3));
    let (id, effects) = harness.mutate(move_one());
    harness.reply(moves(&effects)[0].0, stale(4));
    let (_, effects) = harness.intent(Intent::ResolveConflict {
        master: master(),
        intent: id,
        resolution: ConflictResolution::Rebase,
    });
    assert_eq!(moves(&effects)[0].1.expected_revision, 7);
}

#[test]
fn discard_drops_the_change() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.mutate(move_one());
    harness.reply(moves(&effects)[0].0, stale(2));
    let (resolve, effects) = harness.intent(Intent::ResolveConflict {
        master: master(),
        intent: id,
        resolution: ConflictResolution::Discard,
    });
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::Discarded)]
    );
    assert_eq!(
        statuses(&effects, resolve),
        [&IntentStatus::Completed(IntentReply::Done)]
    );
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn resolving_a_change_that_is_not_in_conflict_is_refused() {
    let mut harness = Harness::ready();
    let (id, _) = harness.mutate(move_one());
    let (resolve, effects) = harness.intent(Intent::ResolveConflict {
        master: master(),
        intent: id,
        resolution: ConflictResolution::Discard,
    });
    assert_eq!(
        statuses(&effects, resolve),
        [&IntentStatus::Failed(IntentFailure::InvalidRequest {
            field: String::from("intent")
        })]
    );
    assert_eq!(harness.state.outbox(master())[0].state, OutboxState::Sent);
}

#[test]
fn a_held_conflict_does_not_hold_back_later_changes_of_the_session() {
    let mut harness = Harness::ready();
    let (_, effects) = harness.mutate(move_one());
    harness.reply(moves(&effects)[0].0, stale(2));
    let (_, later) = harness.mutate(Mutation::SendTurn {
        session: qsession(),
        markdown: String::from("after"),
        overrides: TurnOverrides::default(),
        delivery: Delivery::NextTurn,
    });
    request(&later, |body| matches!(body, ClientBody::EnqueueTurn(_)));
    assert_eq!(
        harness.state.outbox(master())[0].state,
        OutboxState::Conflict
    );
}

#[test]
fn discard_policy_fails_at_once() {
    let mut harness = with_policy(ConflictPolicy::Discard);
    let (id, effects) = harness.mutate(move_one());
    let effects = harness.reply(moves(&effects)[0].0, stale(2));
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Failed(IntentFailure::Conflict(_))]
    ));
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn rebase_policy_retries_a_bounded_number_of_times_then_asks() {
    let mut harness = with_policy(ConflictPolicy::Rebase);
    let (id, mut effects) = harness.mutate(move_one());
    for round in 0..MAX_AUTO_REBASES {
        let (corr, _) = moves(&effects)[0];
        effects = harness.reply(corr, stale(10 + round));
        assert_eq!(statuses(&effects, id), [&IntentStatus::Queued]);
        assert_eq!(moves(&effects)[0].1.expected_revision, 10 + round);
    }
    let effects = harness.reply(moves(&effects)[0].0, stale(99));
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Conflict(_)]
    ));
}

#[test]
fn item_no_longer_queued_is_a_terminal_conflict_not_a_rebase() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.mutate(move_one());
    let current = PreconditionCurrent::ItemState(ItemStateW {
        state: ItemState::RUNNING,
        outcome: None,
    });
    let effects = harness.reply(moves(&effects)[0].0, precondition(&current));
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Failed(IntentFailure::Conflict(_))]
    ));
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn uncertain_queue_edit_is_resent_with_the_same_key_and_its_replay_confirms() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.mutate(move_one());
    let (_, first) = moves(&effects)[0];
    let effects = harness.transport(TransportEvent::Closed);
    assert_eq!(statuses(&effects, id), [&IntentStatus::Uncertain]);
    harness.advance(std::time::Duration::from_secs(60));
    let effects = harness.connect_ready();
    let (corr, resent) = moves(&effects)[0];
    assert_eq!(resent, first, "same body, same key");
    let effects = harness.reply(
        corr,
        protocol::ServerBody::QueueItemEdited(protocol::QueueItemEdited {
            item: item(1, 900, ItemState::QUEUED, 2),
            queue_change_seq: 4,
            replayed: protocol::Replayed::Yes,
        }),
    );
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Completed(IntentReply::QueueItemEdited(
            _,
            Replayed::Yes
        ))]
    ));
}
