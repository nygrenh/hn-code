//! Rolling percentiles per phase.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use super::Phase;

/// Samples kept per phase unless asked otherwise.
const WINDOW: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Summary {
    pub(crate) count: usize,
    pub(crate) p50: Duration,
    pub(crate) p95: Duration,
    pub(crate) max: Duration,
}

#[derive(Debug)]
pub(crate) struct FrameStats {
    window: usize,
    phases: BTreeMap<Phase, VecDeque<Duration>>,
}

impl Default for FrameStats {
    fn default() -> Self {
        Self::new(WINDOW)
    }
}

impl FrameStats {
    pub(crate) const fn new(window: usize) -> Self {
        Self {
            window,
            phases: BTreeMap::new(),
        }
    }

    pub(crate) fn record(&mut self, phase: Phase, took: Duration) {
        let samples = self.phases.entry(phase).or_default();
        samples.push_back(took);
        while samples.len() > self.window {
            samples.pop_front();
        }
    }

    pub(crate) fn summaries(&self) -> impl Iterator<Item = (Phase, Summary)> {
        self.phases
            .iter()
            .filter_map(|(phase, samples)| Some((*phase, summarize(samples)?)))
    }

    #[cfg(test)]
    pub(crate) fn summary(&self, phase: Phase) -> Option<Summary> {
        summarize(self.phases.get(&phase)?)
    }
}

/// Nearest-rank percentiles.
fn summarize(samples: &VecDeque<Duration>) -> Option<Summary> {
    let mut sorted: Vec<_> = samples.iter().copied().collect();
    sorted.sort_unstable();
    let rank = |percent: usize| {
        let index = (sorted.len() * percent).div_ceil(100).saturating_sub(1);
        sorted.get(index).copied()
    };
    Some(Summary {
        count: sorted.len(),
        p50: rank(50)?,
        p95: rank(95)?,
        max: rank(100)?,
    })
}
