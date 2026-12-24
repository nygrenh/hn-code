//! The queue of one model server as plain data; every step gets the time.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    time::Duration,
};

use catalog::{ModelServer, QueueOrder, Revision};
use session_runtime::{ModelFamily, WaitedForBy};
use tokio::time::Instant;

/// How long a slot is kept for a family between two requests before others may use it.
pub(super) const KEEP: Duration = Duration::from_secs(10);
/// How much later a request joins that nobody waits for: last at first, but not for ever.
pub(super) const UNAWAITED_DELAY: Duration = Duration::from_secs(5 * 60);

/// When a request or family joined; the lower rank goes first.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Rank {
    since: Instant,
    seq: u64,
}

/// One waiting request, ordered by its rank.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Ticket {
    rank: Rank,
    id: u64,
}

/// Identifies the turn, summary or title that asks.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct PlaceId(u64);

/// Where a waiting request stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Standing {
    /// The request may start; it counts as running.
    Granted,
    /// Others go first.
    Waiting {
        /// Requests that must end before this one starts.
        ahead: u32,
        /// When a kept slot is lent next, if one is kept.
        lent_at: Option<Instant>,
    },
    /// No request starts any more.
    Closed,
}

/// The place a family keeps from its first request until all its work ended or waits.
#[derive(Debug)]
struct Kept {
    rank: Rank,
    holders: BTreeSet<PlaceId>,
    /// Until when a free slot stays free for the family.
    slot_until: Option<Instant>,
}

/// The requests at one model server.
#[derive(Debug)]
pub(super) struct Line {
    /// `None` sets no limit.
    limit: Option<usize>,
    order: QueueOrder,
    revision: Revision,
    running: usize,
    waiting: BTreeMap<Ticket, Option<ModelFamily>>,
    /// Granted, but not picked up by their waiter yet; part of `running`.
    granted: BTreeSet<Ticket>,
    kept: HashMap<ModelFamily, Kept>,
    next: u64,
    closed: bool,
}

impl Line {
    pub(super) fn new(server: &ModelServer) -> Self {
        Self {
            limit: limit_of(server),
            order: server.settings.order,
            revision: server.revision,
            running: 0,
            waiting: BTreeMap::new(),
            granted: BTreeSet::new(),
            kept: HashMap::new(),
            next: 0,
            closed: false,
        }
    }

    /// Applies the settings of `server` unless newer ones are in effect. Running requests go on.
    pub(super) fn configure(&mut self, server: &ModelServer, now: Instant) {
        if server.revision < self.revision {
            return;
        }
        self.revision = server.revision;
        self.limit = limit_of(server);
        self.order = server.settings.order;
        if self.order == QueueOrder::TakeTurns {
            self.kept.clear();
        }
        self.settle(now);
    }

    pub(super) fn new_place(&mut self) -> PlaceId {
        PlaceId(self.next_id())
    }

    /// Adds a request of `place`; [`Self::standing`] says when it may start.
    pub(super) fn join(
        &mut self,
        place: PlaceId,
        family: ModelFamily,
        waited_for_by: WaitedForBy,
        now: Instant,
    ) -> Ticket {
        let id = self.next_id();
        let since = match waited_for_by {
            WaitedForBy::Person => now,
            WaitedForBy::Nobody => now + UNAWAITED_DELAY,
        };
        let mut rank = Rank { since, seq: id };
        let keeps = self.order == QueueOrder::ToEnd && waited_for_by == WaitedForBy::Person;
        if keeps {
            let kept = self.kept.entry(family).or_insert_with(|| Kept {
                rank,
                holders: BTreeSet::new(),
                slot_until: None,
            });
            kept.holders.insert(place);
            rank = kept.rank;
        }
        let ticket = Ticket { rank, id };
        self.waiting.insert(ticket, keeps.then_some(family));
        self.settle(now);
        ticket
    }

    /// Returns where `ticket` stands; after `Granted` the caller owes one [`Self::release`].
    pub(super) fn standing(&mut self, ticket: Ticket, now: Instant) -> Standing {
        self.settle(now);
        if self.granted.remove(&ticket) {
            return Standing::Granted;
        }
        if self.closed {
            return Standing::Closed;
        }
        let limit = self.limit.unwrap_or(usize::MAX);
        let before = self.waiting.range(..ticket).count();
        let ahead = (before + self.taken_before(ticket.rank) + 1).saturating_sub(limit);
        Standing::Waiting {
            ahead: u32::try_from(ahead).unwrap_or(u32::MAX),
            lent_at: self.kept.values().filter_map(|kept| kept.slot_until).min(),
        }
    }

    /// Takes a request out that did not start.
    pub(super) fn withdraw(&mut self, ticket: Ticket, now: Instant) {
        if self.waiting.remove(&ticket).is_none() && self.granted.remove(&ticket) {
            self.running = self.running.saturating_sub(1);
        }
        self.settle(now);
    }

    /// Ends a running request of `family`, or of nobody's place. A family that still has its
    /// place keeps the slot for a while.
    pub(super) fn release(&mut self, family: Option<ModelFamily>, now: Instant) {
        self.running = self.running.saturating_sub(1);
        if let Some(kept) = family.and_then(|family| self.kept.get_mut(&family)) {
            kept.slot_until = Some(now + KEEP);
        }
        self.settle(now);
    }

    /// Ends the claim of `place`; the family's place goes with its last claim.
    pub(super) fn give_up(&mut self, place: PlaceId, family: ModelFamily, now: Instant) {
        if let Some(kept) = self.kept.get_mut(&family)
            && kept.holders.remove(&place)
            && kept.holders.is_empty()
        {
            self.kept.remove(&family);
            self.settle(now);
        }
    }

    /// Lets no further request start; running ones go on.
    pub(super) fn close(&mut self) {
        self.closed = true;
    }

    fn next_id(&mut self) -> u64 {
        self.next = self.next.saturating_add(1);
        self.next
    }

    /// Slots in use, and slots kept for families that go before `rank`.
    fn taken_before(&self, rank: Rank) -> usize {
        let kept = self.kept.values();
        self.running
            + kept
                .filter(|kept| kept.slot_until.is_some() && kept.rank < rank)
                .count()
    }

    /// Ends kept slots that are over, then starts every request that may, lowest rank first.
    fn settle(&mut self, now: Instant) {
        for kept in self.kept.values_mut() {
            kept.slot_until = kept.slot_until.filter(|until| *until > now);
        }
        if self.closed {
            return;
        }
        let limit = self.limit.unwrap_or(usize::MAX);
        let waiting: Vec<_> = self.waiting.keys().copied().collect();
        for ticket in waiting {
            if self.taken_before(ticket.rank) >= limit {
                continue;
            }
            let family = self.waiting.remove(&ticket).flatten();
            if let Some(kept) = family.and_then(|family| self.kept.get_mut(&family)) {
                kept.slot_until = None;
            }
            self.granted.insert(ticket);
            self.running += 1;
        }
    }
}

fn limit_of(server: &ModelServer) -> Option<usize> {
    let limit = server.settings.requests_at_once;
    limit.map(|limit| usize::from(limit.get()))
}

#[cfg(test)]
mod tests;
