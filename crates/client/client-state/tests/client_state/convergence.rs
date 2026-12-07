//! Property: the optimistic queue overlay converges on the master's queue once
//! the outbox drains, whatever the interleaving of replies and feed changes.

use std::collections::VecDeque;

use hn_code_client_state::Effect;
use hn_code_client_state::view::{
    ClientEvent, ConflictResolution, Delivery, Intent, IntentId, IntentStatus, Mutation,
    QueueEntry, QueueMove,
};
use proptest::prelude::*;
use protocol::{
    ClientBody, Corr, ItemState, ItemStateW, MoveTo, PreconditionCurrent, QueueChange, ServerBody,
};

use crate::common::{Harness, events, master, qsession};
use crate::fixtures::{changes, edited, item, item_id, precondition, snapshot};

const ITEMS: u8 = 5;

#[derive(Clone, Debug)]
struct ServerItem {
    id: u8,
    state: ItemState,
    revision: u32,
    steer: bool,
}

/// The master side: an ordered lane, a change counter and what it owes.
struct Master {
    lane: Vec<ServerItem>,
    seq: u64,
    feed: VecDeque<(u64, QueueChange)>,
    replies: Vec<(Corr, ServerBody)>,
}

impl Master {
    fn summary(&self, item_ref: &ServerItem) -> protocol::WorkItemSummary {
        let index = self
            .lane
            .iter()
            .position(|other| other.id == item_ref.id)
            .unwrap();
        let mut summary = item(
            item_ref.id,
            u32::try_from(index).unwrap() * 100 + 100,
            item_ref.state,
            item_ref.revision,
        );
        if item_ref.steer {
            summary.delivery = Some(protocol::Delivery::Steer);
        }
        summary
    }

    /// Emits every item's row, the edited one last; returns its change position.
    fn publish(&mut self, edited_id: u8) -> (u64, protocol::WorkItemSummary) {
        let mut last = None;
        let ids: Vec<u8> = self
            .lane
            .iter()
            .map(|item| item.id)
            .filter(|id| *id != edited_id)
            .chain([edited_id])
            .collect();
        for id in ids {
            let found = self.lane.iter().find(|item| item.id == id).unwrap().clone();
            self.seq += 1;
            let row = self.summary(&found);
            self.feed
                .push_back((self.seq, QueueChange::Upsert(row.clone())));
            last = Some((self.seq, row));
        }
        last.unwrap()
    }

    fn handle(&mut self, corr: Corr, body: &ClientBody) {
        let (id, expected) = match body {
            ClientBody::MoveQueueItem(body) => (body.item_id, Some(body.expected_revision)),
            ClientBody::CancelQueueItem(body) => (body.item_id, body.expected_revision),
            ClientBody::SetQueueItemOptions(body) => (body.item_id, Some(body.expected_revision)),
            _ => return,
        };
        let byte = id.into_bytes()[0];
        let current = self
            .lane
            .iter()
            .find(|item| item.id == byte)
            .unwrap()
            .clone();
        if current.state != ItemState::QUEUED {
            let state = ItemStateW {
                state: current.state,
                outcome: None,
            };
            let reply = precondition(&PreconditionCurrent::ItemState(state));
            return self.replies.push((corr, reply));
        }
        if expected.is_some_and(|expected| expected != current.revision) {
            let reply = precondition(&PreconditionCurrent::Revision(current.revision));
            return self.replies.push((corr, reply));
        }
        let index = self.lane.iter().position(|item| item.id == byte).unwrap();
        let mut moved = self.lane.remove(index);
        moved.revision += 1;
        match body {
            ClientBody::MoveQueueItem(body) => {
                let at = match body.to {
                    MoveTo::Head => 0,
                    MoveTo::Tail => self.lane.len(),
                    MoveTo::Before(anchor) => self
                        .lane
                        .iter()
                        .position(|item| item.id == anchor.into_bytes()[0])
                        .unwrap_or(0),
                    MoveTo::After(anchor) => self
                        .lane
                        .iter()
                        .position(|item| item.id == anchor.into_bytes()[0])
                        .map_or(self.lane.len(), |index| index + 1),
                };
                self.lane.insert(at, moved);
            }
            ClientBody::CancelQueueItem(_) => {
                moved.state = ItemState::CANCELLED;
                self.lane.insert(index, moved);
            }
            ClientBody::SetQueueItemOptions(body) => {
                moved.steer = body.delivery == Some(protocol::Delivery::Steer);
                self.lane.insert(index, moved);
            }
            _ => panic!("matched above"),
        }
        let (seq, row) = self.publish(byte);
        self.replies.push((corr, edited(row, seq)));
    }
}

#[derive(Clone, Debug)]
enum Op {
    Move(u8, u8, u8),
    Cancel(u8),
    Steer(u8, bool),
    ServeOne,
    DeliverFeed(u8),
    DeliverReply(prop::sample::Index),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        (1..=ITEMS, 0..4_u8, 1..=ITEMS).prop_map(|(item, to, anchor)| Op::Move(item, to, anchor)),
        (1..=ITEMS).prop_map(Op::Cancel),
        (1..=ITEMS, any::<bool>()).prop_map(|(item, on)| Op::Steer(item, on)),
        Just(Op::ServeOne),
        (1..4_u8).prop_map(Op::DeliverFeed),
        any::<prop::sample::Index>().prop_map(Op::DeliverReply),
    ]
}

struct Run {
    harness: Harness,
    sub: protocol::SubId,
    master: Master,
    inflight: VecDeque<(Corr, ClientBody)>,
    rebase: bool,
    seen_revisions: Vec<u32>,
}

impl Run {
    fn absorb(&mut self, effects: Vec<Effect>) {
        let mut conflicts: Vec<IntentId> = Vec::new();
        for effect in effects {
            match effect {
                Effect::Send { frame, .. } => {
                    self.inflight.push_back((frame.parts.corr, frame.body))
                }
                Effect::Emit(ClientEvent::Intent {
                    id,
                    status: IntentStatus::Conflict(_),
                    ..
                }) => conflicts.push(id),
                _ => {}
            }
        }
        self.check_monotonic();
        for intent in conflicts {
            let resolution = if self.rebase {
                ConflictResolution::Rebase
            } else {
                ConflictResolution::Discard
            };
            let (_, effects) = self.harness.intent(Intent::ResolveConflict {
                master: master(),
                intent,
                resolution,
            });
            self.absorb(effects);
        }
    }

    /// Authoritative revisions never go backwards.
    fn check_monotonic(&mut self) {
        let view = self.harness.queue();
        for byte in 1..=ITEMS {
            let revision = view.row(item_id(byte)).map_or(0, |row| row.item.revision);
            let seen = &mut self.seen_revisions[usize::from(byte)];
            assert!(revision >= *seen, "item {byte} revision went back");
            *seen = revision;
        }
    }

    fn revision(&self, byte: u8) -> u32 {
        self.harness
            .queue()
            .row(item_id(byte))
            .map_or(1, |row| row.item.revision)
    }

    fn apply(&mut self, op: Op) {
        let session = qsession();
        let mutation = match op {
            Op::Move(byte, to, anchor) => Some(Mutation::MoveQueueItem {
                session,
                item: item_id(byte),
                expected_revision: self.revision(byte),
                to: match to {
                    0 => QueueMove::Head,
                    1 => QueueMove::Tail,
                    2 => QueueMove::Before(item_id(anchor)),
                    _ => QueueMove::After(item_id(anchor)),
                },
            }),
            Op::Cancel(byte) => Some(Mutation::CancelQueueItem {
                session,
                item: item_id(byte),
                expected_revision: Some(self.revision(byte)),
            }),
            Op::Steer(byte, on) => Some(Mutation::SetQueueItemOptions {
                session,
                item: item_id(byte),
                expected_revision: self.revision(byte),
                delivery: Some(if on {
                    Delivery::Steer
                } else {
                    Delivery::NextTurn
                }),
                overrides: None,
            }),
            Op::ServeOne => {
                if let Some((corr, body)) = self.inflight.pop_front() {
                    self.master.handle(corr, &body);
                }
                None
            }
            Op::DeliverFeed(count) => {
                let batch: Vec<_> = (0..count)
                    .filter_map(|_| self.master.feed.pop_front())
                    .collect();
                if !batch.is_empty() {
                    let effects = self.harness.push(self.sub, changes(batch));
                    self.absorb(effects);
                }
                None
            }
            Op::DeliverReply(index) => {
                if !self.master.replies.is_empty() {
                    let (corr, body) = self
                        .master
                        .replies
                        .remove(index.index(self.master.replies.len()));
                    let effects = self.harness.reply(corr, body);
                    self.absorb(effects);
                }
                None
            }
        };
        if let Some(mutation) = mutation {
            let (_, effects) = self.harness.mutate(mutation);
            self.absorb(effects);
        }
    }

    fn drain(&mut self) {
        for _ in 0..10_000 {
            if let Some((corr, body)) = self.inflight.pop_front() {
                self.master.handle(corr, &body);
            } else if let Some((corr, body)) = self.master.replies.pop() {
                let effects = self.harness.reply(corr, body);
                self.absorb(effects);
            } else if let Some(change) = self.master.feed.pop_front() {
                let effects = self.harness.push(self.sub, changes(vec![change]));
                self.absorb(effects);
            } else {
                return;
            }
        }
        panic!("the exchange did not settle");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn overlay_converges_on_the_master_queue(
        ops in prop::collection::vec(op(), 1..48),
        rebase in any::<bool>(),
    ) {
        let mut harness = Harness::ready();
        let sub = harness.open_queue();
        let lane: Vec<ServerItem> = (1..=ITEMS)
            .map(|id| ServerItem { id, state: ItemState::QUEUED, revision: 1, steer: false })
            .collect();
        let master = Master { lane, seq: 10, feed: VecDeque::new(), replies: Vec::new() };
        let rows = master.lane.iter().map(|item| master.summary(item)).collect();
        let effects = harness.push(sub, snapshot(rows, 10));
        let announced = events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::QueueChanged { .. }));
        prop_assert!(announced);
        let mut run = Run {
            harness,
            sub,
            master,
            inflight: VecDeque::new(),
            rebase,
            seen_revisions: vec![0; usize::from(ITEMS) + 1],
        };
        for op in ops {
            run.apply(op);
        }
        run.drain();

        prop_assert!(run.harness.state.outbox(crate::common::master()).is_empty());
        let view = run.harness.queue();
        let queued = ItemState::QUEUED.get();
        let shown: Vec<(u8, u16, u32, bool)> = view.lanes[0]
            .entries
            .iter()
            .map(|entry| {
                let QueueEntry::Item(row) = entry else { panic!("no provisional rows remain") };
                assert!(row.is_settled());
                let item = &row.item;
                (
                    item.id.id().into_bytes()[0],
                    item.state.code(),
                    item.revision,
                    item.delivery == Some(Delivery::Steer),
                )
            })
            .collect();
        let expected: Vec<(u8, u16, u32, bool)> = run
            .master
            .lane
            .iter()
            .map(|item| (item.id, item.state.get(), item.revision, item.steer))
            .collect();
        // Queued rows by position, then terminal ones in any order.
        let (shown_queued, mut shown_done): (Vec<_>, Vec<_>) =
            shown.into_iter().partition(|(_, state, ..)| *state == queued);
        let (expected_queued, mut expected_done): (Vec<_>, Vec<_>) =
            expected.into_iter().partition(|(_, state, ..)| *state == queued);
        prop_assert_eq!(&shown_queued, &expected_queued);
        shown_done.sort_unstable();
        expected_done.sort_unstable();
        prop_assert_eq!(&shown_done, &expected_done);
    }
}
