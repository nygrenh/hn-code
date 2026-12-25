//! Who has a slot for how long: counting the time, keeping a slot between requests, leaving it.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::time::Duration;

use catalog::QueueOrder;
use session_runtime::{Asker, WorkOrigin};
use tokio::time::Instant;

use super::{Line, PlaceId, turn::Turn};

impl Line {
    /// A turn of `asker` has no slot any more.
    pub(super) fn slot_left(&mut self, asker: &Asker, now: Instant) {
        if asker.origin == WorkOrigin::Agent {
            let end = self.end_of_line(now);
            self.seats.slot_left(asker, self.switch.stretch(), end);
        }
    }

    /// Counts the time since the last step, then ends kept slots that are over.
    pub(super) fn pass(&mut self, now: Instant) {
        self.count_time(now);
        self.end_kept(now, |turn| {
            turn.kept_until.is_some_and(|until| until <= now)
        });
    }

    fn count_time(&mut self, now: Instant) {
        let (mut persons, mut others) = (Duration::ZERO, Duration::ZERO);
        for turn in self.turns.values().filter(|turn| turn.has_slot()) {
            let until = turn.kept_until.map_or(now, |until| until.min(now));
            let time = until.saturating_duration_since(self.counted_to);
            match turn.asker.origin {
                WorkOrigin::Person => persons += time,
                WorkOrigin::Nobody => others += time,
                WorkOrigin::Agent => {
                    others += time;
                    self.seats.charge(&turn.asker, time);
                }
            }
        }
        self.counted_to = self.counted_to.max(now);
        let others_wait = self.waiting.iter().any(|ticket| {
            let turn = self.turns.get(&ticket.place);
            turn.is_some_and(|turn| turn.asker.origin != WorkOrigin::Person)
        });
        self.persons_lead = if others_wait {
            (self.persons_lead + persons).saturating_sub(others)
        } else {
            Duration::ZERO
        };
    }

    /// Ends the kept slots of turns that `over` selects; the turns go on without one.
    fn end_kept(&mut self, now: Instant, over: impl Fn(&Turn) -> bool) {
        let mut left = Vec::new();
        for turn in self.turns.values_mut() {
            if turn.is_kept() && over(turn) {
                turn.kept_until = None;
                left.push(turn.asker);
            }
        }
        for asker in left {
            self.slot_left(&asker, now);
        }
    }

    /// Ends kept slots that new settings have no room for, the latest turn first.
    pub(super) fn drop_extra_kept(&mut self, now: Instant) {
        let room = match self.order {
            QueueOrder::ToEnd => self.slots().saturating_sub(self.running),
            QueueOrder::TakeTurns => 0,
        };
        let mut kept: Vec<_> = self.turns.values().filter(|turn| turn.is_kept()).collect();
        kept.sort_unstable_by_key(|turn| turn.rank);
        if let Some(first_extra) = kept.get(room).map(|turn| turn.rank) {
            self.end_kept(now, |turn| turn.rank >= first_extra);
        }
    }

    /// Ends a request; its turn keeps the slot until `keep`, if one may be kept.
    pub(super) fn end_request(&mut self, place: PlaceId, keep: Option<Instant>, now: Instant) {
        self.running = self.running.saturating_sub(1);
        let room = self.order == QueueOrder::ToEnd && self.taken() < self.slots();
        let Some(turn) = self.turns.get_mut(&place) else {
            return;
        };
        turn.running = turn.running.saturating_sub(1);
        turn.sent = None;
        if turn.running > 0 {
            return;
        }
        // A title is one request, so nothing follows it.
        turn.kept_until = keep.filter(|_| room && turn.asker.origin != WorkOrigin::Nobody);
        if turn.kept_until.is_none() {
            let asker = turn.asker;
            self.slot_left(&asker, now);
        }
    }
}
