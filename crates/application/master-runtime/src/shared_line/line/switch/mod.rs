//! What it costs a model server to change conversations, and the stretch that follows from it.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{collections::VecDeque, time::Duration};

use session_runtime::{Asker, WorkAgent, WorkOrigin};
use tokio::time::Instant;

/// The stretch until a switch was measured.
pub(super) const UNMEASURED_STRETCH: Duration = Duration::from_secs(5 * 60);
/// The shortest stretch, however cheap a switch is.
pub(super) const SHORTEST_STRETCH: Duration = Duration::from_secs(2 * 60);
/// A stretch is this many switches long, so changing costs about a tenth of the time.
const STRETCH_PER_SWITCH: u32 = 10;

/// Times of each kind that are kept; old ones go, so a changed server is measured anew.
const SAMPLES: usize = 9;
/// Fewer times say nothing, since one of them may be an outlier.
const ENOUGH_SAMPLES: usize = 3;
/// Conversations remembered; one that is forgotten only gives no sample.
const KNOWN_CONVERSATIONS: usize = 1_000;

/// What the server read last; a title is a conversation of its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Conversation {
    agent: WorkAgent,
    is_title: bool,
}

/// Whether a request finds its conversation still in the memory of the server.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Reading {
    /// The server read this conversation last.
    Same,
    /// The server read it before, and since then enough others to need all its slots.
    Switched,
}

/// Times from a sent request to the first piece of its answer.
#[derive(Debug, Default)]
struct Samples(VecDeque<Duration>);

/// Measures what a switch costs.
#[derive(Debug, Default)]
pub(super) struct SwitchCost {
    /// Conversations by when the server read them last, newest first.
    read: VecDeque<Conversation>,
    same: Samples,
    switched: Samples,
}

impl SwitchCost {
    /// A request of `asker` goes to a server with `slots`. Returns `None` when nothing follows
    /// from its time: a first request, or one in between with several slots.
    pub(super) fn reads(&mut self, asker: &Asker, slots: usize) -> Option<Reading> {
        let conversation = Conversation {
            agent: asker.agent,
            is_title: asker.origin == WorkOrigin::Nobody,
        };
        let others_since = self.read.iter().position(|read| *read == conversation);
        if let Some(at) = others_since {
            self.read.remove(at);
        }
        self.read.push_front(conversation);
        self.read.truncate(KNOWN_CONVERSATIONS);
        match others_since? {
            0 => Some(Reading::Same),
            others if others >= slots => Some(Reading::Switched),
            _ => None,
        }
    }

    pub(super) fn add(&mut self, reading: Reading, time: Duration) {
        match reading {
            Reading::Same => self.same.add(time),
            Reading::Switched => self.switched.add(time),
        }
    }

    /// Forgets every time, because the server works under other conditions now.
    pub(super) fn forget(&mut self) {
        *self = Self::default();
    }

    /// How much longer the answer takes after a switch; `None` until enough was measured.
    pub(super) fn cost(&self) -> Option<Duration> {
        let (switched, same) = (self.switched.median()?, self.same.median()?);
        Some(switched.saturating_sub(same))
    }

    /// How long a group may have the model before the next in line gets it.
    pub(super) fn stretch(&self) -> Duration {
        self.cost().map_or(UNMEASURED_STRETCH, |cost| {
            cost.saturating_mul(STRETCH_PER_SWITCH)
                .max(SHORTEST_STRETCH)
        })
    }
}

impl Samples {
    fn add(&mut self, time: Duration) {
        self.0.push_front(time);
        self.0.truncate(SAMPLES);
    }

    /// The median, which one slow start or cached prompt cannot move.
    fn median(&self) -> Option<Duration> {
        if self.0.len() < ENOUGH_SAMPLES {
            return None;
        }
        let mut sorted: Vec<_> = self.0.iter().copied().collect();
        sorted.sort_unstable();
        sorted.get((sorted.len() - 1) / 2).copied()
    }
}

#[cfg(test)]
mod tests;
