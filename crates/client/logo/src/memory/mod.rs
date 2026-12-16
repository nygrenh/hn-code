//! What the logo remembers between runs, so it rarely repeats itself.
use crate::prelude::*;

use std::collections::BTreeMap;

use crate::catalog::{Family, Tier, VariantId};
use crate::event::Moment;
use crate::units::{Day, Seed, Stamp};

/// How often a variant has played.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Seen {
    /// Plays.
    pub count: u32,
    /// The latest.
    pub last: Stamp,
}

/// Random effects played on one day.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Ambient {
    /// The day counted.
    pub day: Day,
    /// Plays that day.
    pub count: u8,
}

/// A passive record; the host stores it and hands it back.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Memory {
    /// Seed of this installation.
    pub seed: Seed,
    /// Sequences played.
    pub plays: u64,
    /// Plays per variant.
    pub seen: BTreeMap<VariantId, Seen>,
    /// The latest picks per moment, oldest first.
    pub recent: BTreeMap<Moment, Vec<VariantId>>,
    /// When each tier last played.
    pub tiers: BTreeMap<Tier, Stamp>,
    /// Today's random effects.
    pub ambient: Ambient,
    /// The day of the last launch.
    pub launched: Option<Day>,
    /// The last denied approval.
    pub denied: Option<Stamp>,
    /// How root mode was last entered; decides the exit word.
    pub root: Option<Family>,
}

impl Memory {
    /// Picks kept per moment.
    const RECENT: usize = 8;

    pub(crate) fn record(&mut self, id: VariantId, moment: Moment, tier: Tier, at: Stamp) {
        self.plays = self.plays.saturating_add(1);
        let seen = self.seen.entry(id).or_default();
        seen.count = seen.count.saturating_add(1);
        seen.last = at;
        let recent = self.recent.entry(moment).or_default();
        recent.push(id);
        let excess = recent.len().saturating_sub(Self::RECENT);
        recent.drain(..excess);
        self.tiers.insert(tier, at);
    }

    /// Time since `id` last played.
    pub(crate) fn since(&self, id: VariantId, now: Stamp) -> Option<Duration> {
        self.seen.get(&id).map(|seen| now.since(seen.last))
    }

    pub(crate) fn ambient_on(&self, day: Day) -> u8 {
        if self.ambient.day == day {
            self.ambient.count
        } else {
            0
        }
    }

    pub(crate) fn count_ambient(&mut self, day: Day) {
        self.ambient = Ambient {
            day,
            count: self.ambient_on(day).saturating_add(1),
        };
    }
}
