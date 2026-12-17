//! Turns effects down while the window stays slow, and back up once it recovers.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::{Budgets, Phase, Sample};

/// Startup work is not judged.
const GRACE: Duration = Duration::from_secs(5);
/// Seconds looked back over, and how many of them must be slow, to turn effects down.
const ENTER_WITHIN: u64 = 8;
const ENTER_SLOW: usize = 5;
/// Effects stay down only while this many of the last [`LEAVE_WITHIN`] seconds were slow.
const LEAVE_WITHIN: u64 = 20;
const STAY_SLOW: usize = 3;
/// Over-budget samples that make a second slow, so one hitch does not.
const SLOW_SAMPLES: u32 = 2;
/// A longer gap between frames is a suspended window, not a slow one.
const SUSPENDED: Duration = Duration::from_millis(500);
/// How often recovery is looked for without samples; rare, so its own redraws keep nothing slow.
pub(crate) const RECHECK: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, Default)]
struct Tally {
    samples: u32,
    over: u32,
}

impl Tally {
    /// Whether the 95th percentile was over budget.
    const fn slow(self) -> bool {
        self.over >= SLOW_SAMPLES && self.over.saturating_mul(20) > self.samples
    }
}

#[derive(Debug)]
pub(crate) struct Degrade {
    started: Instant,
    /// Samples by the second since `started` in which they were taken.
    seconds: BTreeMap<u64, BTreeMap<Phase, Tally>>,
    reduced: bool,
}

impl Default for Degrade {
    fn default() -> Self {
        Self::new(Instant::now())
    }
}

impl Degrade {
    pub(crate) const fn new(started: Instant) -> Self {
        Self {
            started,
            seconds: BTreeMap::new(),
            reduced: false,
        }
    }

    pub(crate) const fn reduced(&self) -> bool {
        self.reduced
    }

    /// Takes in `samples`, which may be empty, and decides again as of `now`.
    pub(crate) fn observe(&mut self, samples: &[Sample], budgets: Budgets, now: Instant) {
        for sample in samples {
            self.tally(*sample, budgets);
        }
        let second = now.saturating_duration_since(self.started).as_secs();
        self.seconds
            .retain(|at, _| at.saturating_add(LEAVE_WITHIN) > second);
        let within = if self.reduced {
            LEAVE_WITHIN
        } else {
            ENTER_WITHIN
        };
        let slow: Vec<Phase> = self
            .seconds
            .iter()
            .filter(|(at, _)| at.saturating_add(within) > second)
            .filter_map(|(_, phases)| {
                let slow = phases.iter().find(|(_, tally)| tally.slow());
                slow.map(|(phase, _)| *phase)
            })
            .collect();
        if !self.reduced && slow.len() >= ENTER_SLOW {
            self.reduced = true;
            tracing::warn!(
                target: "hn_code_gui::perf",
                phase = ?slow.last(),
                slow_seconds = slow.len(),
                "the window stays slow, turning effects down"
            );
        } else if self.reduced && slow.len() < STAY_SLOW {
            self.reduced = false;
            tracing::info!(target: "hn_code_gui::perf", "the window recovered, effects are back");
        }
    }

    fn tally(&mut self, sample: Sample, budgets: Budgets) {
        let Some(since) = sample.at.checked_duration_since(self.started) else {
            return;
        };
        let suspended = sample.phase == Phase::Interval && sample.took > SUSPENDED;
        let Some(limit) = budgets.limit(sample.phase) else {
            return;
        };
        if since < GRACE || suspended {
            return;
        }
        let phases = self.seconds.entry(since.as_secs()).or_default();
        let tally = phases.entry(sample.phase).or_default();
        tally.samples = tally.samples.saturating_add(1);
        tally.over = tally.over.saturating_add(u32::from(sample.took > limit));
    }
}
