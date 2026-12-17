//! UI thread timing and work counters.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Duration;

pub(crate) use budget::Budgets;
pub(crate) use counters::{Counters, count};
pub(crate) use probe::{Sample, probe};
pub(crate) use slow_log::SlowLog;
pub(crate) use stats::FrameStats;

mod budget;
mod counters;
mod probe;
mod slow_log;
mod stats;

/// A timed part of the UI thread's work.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Phase {
    Update,
    View,
    Layout,
    /// View plus the layout that followed it.
    Rebuild,
    /// One event through the widget tree.
    Event,
    /// Draw recording, not GPU work.
    Draw,
    /// Between redraws while a widget animates.
    Interval,
}

#[derive(Clone, Debug)]
pub(crate) enum PerfMsg {
    /// Samples the probe gathered since its last batch.
    Frames(Vec<Sample>),
}

/// What the app knows about its own speed.
#[derive(Debug, Default)]
pub(crate) struct Perf {
    budgets: Budgets,
    stats: FrameStats,
    /// For `update`; the probe logs the phases it times itself.
    slow: SlowLog,
}

impl Perf {
    pub(crate) const fn budgets(&self) -> Budgets {
        self.budgets
    }

    #[cfg(test)]
    pub(crate) const fn stats(&self) -> &FrameStats {
        &self.stats
    }

    pub(crate) fn updated(&mut self, took: Duration) {
        self.stats.record(Phase::Update, took);
        self.slow.observe(
            Phase::Update,
            took,
            self.budgets,
            0,
            std::time::Instant::now(),
        );
    }

    pub(crate) fn absorb(&mut self, message: PerfMsg) {
        let PerfMsg::Frames(samples) = message;
        for sample in samples {
            self.stats.record(sample.phase, sample.took);
        }
        if tracing::enabled!(target: "hn_code_gui::perf", tracing::Level::DEBUG) {
            for (phase, summary) in self.stats.summaries() {
                tracing::debug!(target: "hn_code_gui::perf", ?phase, ?summary, "recent frames");
            }
        }
    }
}
