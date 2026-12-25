//! One line for a limited number of slots, as plain data; every step gets the time.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use catalog::{ModelServer, QueueOrder, Revision};
use session_runtime::{Asker, WorkOrigin};
use tokio::time::Instant;

use seats::Seats;
use switch::SwitchCost;
use turn::Turn;

use switch::Reading;

pub(super) use measure::Measured;

mod measure;
mod order;
mod seats;
mod slots;
mod switch;
mod turn;

/// How long a slot is kept for a turn between two requests before others may use it.
pub(super) const KEEP: Duration = Duration::from_secs(10);
/// How much later a request joins that nobody waits for: last at first, but not for ever.
pub(super) const UNAWAITED_DELAY: Duration = Duration::from_secs(5 * 60);

/// When something joined; the lower rank goes first.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Rank {
    since: Instant,
    seq: u64,
}

/// One waiting request.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Ticket {
    rank: Rank,
    place: PlaceId,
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

/// The requests that share the slots.
#[derive(Debug)]
pub(super) struct Line {
    /// `None` sets no limit.
    limit: Option<usize>,
    order: QueueOrder,
    revision: Revision,
    running: usize,
    turns: BTreeMap<PlaceId, Turn>,
    waiting: BTreeSet<Ticket>,
    /// Granted, but not picked up by their waiter yet; part of `running`.
    granted: BTreeSet<Ticket>,
    seats: Seats,
    /// How much longer persons had slots than the others, while others waited.
    persons_lead: Duration,
    switch: SwitchCost,
    /// Up to when the time with a slot is counted.
    counted_to: Instant,
    next: u64,
    closed: bool,
}

impl Line {
    pub(super) fn new(limit: Option<usize>, order: QueueOrder, revision: Revision) -> Self {
        Self {
            limit,
            order,
            revision,
            running: 0,
            turns: BTreeMap::new(),
            waiting: BTreeSet::new(),
            granted: BTreeSet::new(),
            seats: Seats::default(),
            persons_lead: Duration::ZERO,
            switch: SwitchCost::default(),
            counted_to: Instant::now(),
            next: 0,
            closed: false,
        }
    }

    pub(super) fn of_server(server: &ModelServer) -> Self {
        Self::new(limit_of(server), server.settings.order, server.revision)
    }

    /// Applies the settings of `server` unless newer ones are in effect. Running requests go on.
    pub(super) fn configure(&mut self, server: &ModelServer, now: Instant) {
        if server.revision < self.revision {
            return;
        }
        self.pass(now);
        self.revision = server.revision;
        self.order = server.settings.order;
        if self.limit != limit_of(server) {
            self.limit = limit_of(server);
            self.switch.forget();
        }
        self.drop_extra_kept(now);
        self.start();
    }

    pub(super) fn new_place(&mut self) -> PlaceId {
        PlaceId(self.next_id())
    }

    /// Adds a request of `place`; [`Self::standing`] says when it may start.
    pub(super) fn join(&mut self, place: PlaceId, asker: Asker, now: Instant) -> Ticket {
        self.pass(now);
        let mut rank = self.end_of_line(now);
        if asker.origin == WorkOrigin::Nobody {
            rank.since += UNAWAITED_DELAY;
        }
        if !self.turns.contains_key(&place) {
            self.add_turn(place, asker, rank);
        }
        let ticket = Ticket { rank, place };
        self.waiting.insert(ticket);
        self.start();
        ticket
    }

    /// Returns where `ticket` stands; after `Granted` the caller owes one [`Self::release`].
    pub(super) fn standing(&mut self, ticket: Ticket, now: Instant) -> Standing {
        self.pass(now);
        self.start();
        if self.granted.remove(&ticket) {
            return Standing::Granted;
        }
        if self.closed {
            return Standing::Closed;
        }
        let own = self.positions().find(|other| other.ticket == ticket);
        let before = self.positions().filter(|other| Some(*other) < own).count();
        let ahead = (before + self.taken() + 1).saturating_sub(self.slots());
        Standing::Waiting {
            ahead: u32::try_from(ahead).unwrap_or(u32::MAX),
            lent_at: self.turns.values().filter_map(|turn| turn.kept_until).min(),
        }
    }

    /// Takes a request out that did not start.
    pub(super) fn withdraw(&mut self, ticket: Ticket, now: Instant) {
        self.pass(now);
        if !self.waiting.remove(&ticket) && self.granted.remove(&ticket) {
            self.end_request(ticket.place, None, now);
        }
        self.start();
    }

    /// Ends a running request of `place`. A turn that goes on keeps the slot for a while.
    pub(super) fn release(&mut self, place: PlaceId, now: Instant) {
        self.pass(now);
        self.end_request(place, Some(now + KEEP), now);
        self.start();
    }

    /// Ends the turn of `place`. A request of it that still waits goes to the end of the line.
    pub(super) fn give_up(&mut self, place: PlaceId, now: Instant) {
        self.pass(now);
        let Some(turn) = self.turns.remove(&place) else {
            return;
        };
        if turn.has_slot() {
            self.slot_left(&turn.asker, now);
        }
        self.leave_seat(&turn.asker);
        if self.waiting.iter().any(|ticket| ticket.place == place) {
            let rank = self.end_of_line(now);
            self.add_turn(place, turn.asker, rank);
        }
        self.start();
    }

    /// Lets no further request start; running ones go on.
    pub(super) fn close(&mut self) {
        self.closed = true;
    }

    fn next_id(&mut self) -> u64 {
        self.next = self.next.saturating_add(1);
        self.next
    }

    fn end_of_line(&mut self, now: Instant) -> Rank {
        Rank {
            since: now,
            seq: self.next_id(),
        }
    }

    fn slots(&self) -> usize {
        self.limit.unwrap_or(usize::MAX)
    }

    /// Slots in use or kept.
    fn taken(&self) -> usize {
        self.running + self.turns.values().filter(|turn| turn.is_kept()).count()
    }

    fn add_turn(&mut self, place: PlaceId, asker: Asker, rank: Rank) {
        if asker.origin == WorkOrigin::Agent {
            self.seats.add_turn(&asker, rank);
        }
        self.turns.insert(place, Turn::waiting(asker, rank));
    }

    fn leave_seat(&mut self, asker: &Asker) {
        if asker.origin == WorkOrigin::Agent {
            self.seats.remove_turn(asker);
        }
    }

    /// Starts every request that may: first those whose turn has a slot, then the next in line.
    fn start(&mut self) {
        if self.closed {
            return;
        }
        let has_kept = |ticket: &&Ticket| {
            let turn = self.turns.get(&ticket.place);
            turn.is_some_and(Turn::is_kept)
        };
        let go_on: Vec<_> = self.waiting.iter().filter(has_kept).copied().collect();
        for ticket in go_on {
            // An earlier one of the same turn may have taken the slot.
            if self.turns.get(&ticket.place).is_some_and(Turn::is_kept) {
                self.grant(ticket);
            }
        }
        while self.taken() < self.slots() {
            let Some(next) = self.positions().min() else {
                break;
            };
            self.grant(next.ticket);
        }
    }

    fn grant(&mut self, ticket: Ticket) {
        self.waiting.remove(&ticket);
        self.granted.insert(ticket);
        self.running += 1;
        if let Some(turn) = self.turns.get_mut(&ticket.place) {
            turn.running += 1;
            turn.kept_until = None;
        }
    }
}

fn limit_of(server: &ModelServer) -> Option<usize> {
    let limit = server.settings.requests_at_once;
    limit.map(|limit| usize::from(limit.get()))
}

#[cfg(test)]
mod tests;
