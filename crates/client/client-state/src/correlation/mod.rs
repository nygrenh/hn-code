//! `corr → Pending`: which reply each in-flight request expects.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::BTreeMap;
use std::time::Instant;

use protocol::{Corr, Kind, SubId};

use crate::view::IntentId;

/// Why a request was sent, which decides what its reply does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Purpose {
    Ping,
    Pair,
    Read(IntentId),
    Outbox(IntentId),
    /// A change sent once, outside the outbox, because it holds a secret.
    Direct(IntentId),
    Subscribe(SubId),
    Unsubscribe(SubId),
}

/// One in-flight request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Pending {
    pub(crate) expected: Kind,
    pub(crate) purpose: Purpose,
    pub(crate) deadline: Instant,
}

/// Per-connection correlation table. A `corr` is never reused while in flight.
#[derive(Debug)]
pub(crate) struct CorrTable {
    next: u32,
    pending: BTreeMap<Corr, Pending>,
}

impl CorrTable {
    pub(crate) const fn new() -> Self {
        Self {
            next: 1,
            pending: BTreeMap::new(),
        }
    }

    /// Records a request and returns its `corr` (never 0).
    pub(crate) fn insert(&mut self, pending: Pending) -> Corr {
        let mut corr = Corr(self.next);
        while corr.0 == 0 || self.pending.contains_key(&corr) {
            corr = Corr(corr.0.wrapping_add(1));
        }
        self.next = corr.0.wrapping_add(1);
        self.pending.insert(corr, pending);
        corr
    }

    pub(crate) fn take(&mut self, corr: Corr) -> Option<Pending> {
        self.pending.remove(&corr)
    }

    /// Requests that count against `max_inflight`; pings are exempt.
    pub(crate) fn inflight(&self) -> usize {
        self.pending
            .values()
            .filter(|pending| pending.purpose != Purpose::Ping)
            .count()
    }

    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.pending.values().map(|pending| pending.deadline).min()
    }

    /// Removes and returns the requests whose deadline has passed.
    pub(crate) fn expire(&mut self, now: Instant) -> Vec<(Corr, Pending)> {
        let expired: Vec<Corr> = self
            .pending
            .iter()
            .filter(|(_, pending)| pending.deadline <= now)
            .map(|(corr, _)| *corr)
            .collect();
        expired
            .into_iter()
            .filter_map(|corr| self.pending.remove(&corr).map(|pending| (corr, pending)))
            .collect()
    }

    /// Empties the table when the connection ends and starts over.
    pub(crate) fn reset(&mut self) -> Vec<Pending> {
        self.next = 1;
        std::mem::take(&mut self.pending).into_values().collect()
    }
}
