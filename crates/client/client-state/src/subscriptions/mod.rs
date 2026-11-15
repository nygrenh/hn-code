//! Which scopes the client wants and which subscription ids currently serve them.
//!
//! Sub ids die with their connection or reset. Wanted scopes survive; each new
//! subscription starts from the projection's own cursor (S3-2 §5.5).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::BTreeMap;
use std::time::Instant;

use id_base::SessionId;
use protocol::SubId;

use crate::view::{DeltaPreference, FollowMode};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Target {
    SessionList,
    Attention,
    Session(SessionId),
    Queue(SessionId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Wanted {
    pub(crate) deltas: DeltaPreference,
    pub(crate) follow: FollowMode,
    /// Not before this time, after a retryable refusal.
    pub(crate) retry_at: Option<Instant>,
    /// The master ended it; wait for the next connection.
    pub(crate) suspended: bool,
}

impl Wanted {
    pub(crate) const fn new(deltas: DeltaPreference, follow: FollowMode) -> Self {
        Self {
            deltas,
            follow,
            retry_at: None,
            suspended: false,
        }
    }
}

/// Subscriptions of one master.
#[derive(Debug)]
pub(crate) struct SubTable {
    next: u32,
    wanted: BTreeMap<Target, Wanted>,
    active: BTreeMap<SubId, Target>,
}

/// How a push's sub id relates to this client.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SubLookup {
    Active(Target),
    /// Issued earlier and now dead: its frames may still be in flight.
    Stale,
    Unknown,
}

impl SubTable {
    pub(crate) const fn new() -> Self {
        Self {
            next: 1,
            wanted: BTreeMap::new(),
            active: BTreeMap::new(),
        }
    }

    pub(crate) fn want(&mut self, target: Target, wanted: Wanted) {
        self.wanted.insert(target, wanted);
    }

    pub(crate) fn unwant(&mut self, target: Target) {
        self.wanted.remove(&target);
    }

    pub(crate) fn is_wanted(&self, target: Target) -> bool {
        self.wanted.contains_key(&target)
    }

    /// Scopes to subscribe now, up to `room` of them.
    pub(crate) fn due(&self, now: Instant, room: usize) -> Vec<(Target, Wanted)> {
        self.wanted
            .iter()
            .filter(|(target, wanted)| {
                !wanted.suspended
                    && wanted.retry_at.is_none_or(|at| at <= now)
                    && !self.active.values().any(|active| active == *target)
            })
            .take(room)
            .map(|(target, wanted)| (*target, *wanted))
            .collect()
    }

    pub(crate) fn activate(&mut self, target: Target) -> SubId {
        let mut id = SubId(self.next);
        while id.0 == 0 || self.active.contains_key(&id) {
            id = SubId(id.0.wrapping_add(1));
        }
        self.next = id.0.wrapping_add(1);
        self.active.insert(id, target);
        id
    }

    pub(crate) fn lookup(&self, sub: SubId) -> SubLookup {
        match self.active.get(&sub) {
            Some(target) => SubLookup::Active(*target),
            None if sub.0 != 0 && sub.0 < self.next => SubLookup::Stale,
            None => SubLookup::Unknown,
        }
    }

    pub(crate) fn drop_sub(&mut self, sub: SubId) -> Option<Target> {
        self.active.remove(&sub)
    }

    /// The sub currently serving `target`.
    pub(crate) fn sub_of(&self, target: Target) -> Option<SubId> {
        self.active
            .iter()
            .find(|(_, active)| **active == target)
            .map(|(sub, _)| *sub)
    }

    pub(crate) fn active_count(&self) -> usize {
        self.active.len()
    }

    pub(crate) fn delay(&mut self, target: Target, retry_at: Instant) {
        if let Some(wanted) = self.wanted.get_mut(&target) {
            wanted.retry_at = Some(retry_at);
        }
    }

    pub(crate) fn suspend(&mut self, target: Target) {
        if let Some(wanted) = self.wanted.get_mut(&target) {
            wanted.suspended = true;
        }
    }

    /// The connection ended: all ids die, and sub numbering starts over.
    pub(crate) fn connection_lost(&mut self) -> Vec<Target> {
        self.next = 1;
        for wanted in self.wanted.values_mut() {
            wanted.suspended = false;
            wanted.retry_at = None;
        }
        std::mem::take(&mut self.active).into_values().collect()
    }

    /// The next future retry; one already due waits for room, not for time.
    pub(crate) fn next_retry(&self, now: Instant) -> Option<Instant> {
        self.wanted
            .values()
            .filter(|wanted| !wanted.suspended)
            .filter_map(|wanted| wanted.retry_at)
            .filter(|at| *at > now)
            .min()
    }
}
