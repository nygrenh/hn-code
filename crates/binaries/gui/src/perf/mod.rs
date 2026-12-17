//! UI thread timing, work counters and the stall watchdog.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::{Duration, Instant};

use iced::Task;
use iced::futures::channel::mpsc;

use crate::app::Message;

pub(crate) use budget::Budgets;
pub(crate) use counters::{Counters, count};
#[cfg(test)]
pub(crate) use degrade::Degrade;
pub(crate) use degrade::RECHECK;
pub(crate) use heartbeat::{Beat, Heartbeat, Work};
pub(crate) use probe::{Sample, probe};
pub(crate) use slow_log::SlowLog;
pub(crate) use stats::FrameStats;
pub(crate) use watchdog::Stall;
#[cfg(test)]
pub(crate) use watchdog::{Detector, Finding, Watchdog};

mod budget;
mod counters;
mod degrade;
mod heartbeat;
mod probe;
mod slow_log;
mod stats;
mod watchdog;

/// Stalls waiting for the UI thread; further ones are dropped.
const STALL_QUEUE: usize = 4;
/// The longest closing waits for the watchdog thread.
const JOIN_WITHIN: Duration = Duration::from_millis(500);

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
    /// The UI thread was stalled and is back.
    Stalled(Stall),
    /// Effects are down and it is time to see whether they can return.
    Recheck,
}

/// What the app knows about its own speed.
#[derive(Debug, Default)]
pub(crate) struct Perf {
    budgets: Budgets,
    stats: FrameStats,
    /// For `update`; the probe logs the phases it times itself.
    slow: SlowLog,
    beat: Heartbeat,
    degrade: degrade::Degrade,
    watchdog: Option<watchdog::Watchdog>,
    /// When the program started, until the first frame reports it.
    launched: Option<Instant>,
}

impl Perf {
    pub(crate) const fn budgets(&self) -> Budgets {
        self.budgets
    }

    /// Times the first frame from `at`.
    pub(crate) const fn launched_at(&mut self, at: Instant) {
        self.launched = Some(at);
    }

    pub(crate) const fn launched(&self) -> Option<Instant> {
        self.launched
    }

    /// Whether effects are turned down because the window stays slow.
    pub(crate) const fn reduced(&self) -> bool {
        self.degrade.reduced()
    }

    pub(crate) const fn beat(&self) -> &Heartbeat {
        &self.beat
    }

    /// Starts the watchdog; the task delivers its stalls. Without a thread the app runs unguarded.
    pub(crate) fn watch(&mut self) -> Task<Message> {
        self.watch_with(watchdog::spawn)
    }

    pub(crate) fn watch_with(&mut self, spawn: watchdog::Spawn) -> Task<Message> {
        let (stalls, received) = mpsc::channel(STALL_QUEUE);
        let report = move |stall| {
            if stalls.clone().try_send(stall).is_err() {
                tracing::debug!(target: "hn_code_gui::perf", "stall not delivered");
            }
        };
        match watchdog::Watchdog::start(spawn, self.beat.clone(), self.budgets, report) {
            Ok(watchdog) => {
                self.watchdog = Some(watchdog);
                Task::run(received, |stall| Message::Perf(PerfMsg::Stalled(stall)))
            }
            Err(error) => {
                tracing::warn!(%error, "ui stalls will not be reported");
                Task::none()
            }
        }
    }

    pub(crate) fn unwatch(&mut self) {
        if let Some(watchdog) = self.watchdog.take()
            && let Err(error) = watchdog.shutdown(JOIN_WITHIN)
        {
            tracing::warn!(%error, "ui watchdog");
        }
    }

    #[cfg(test)]
    pub(crate) const fn watching(&self) -> bool {
        self.watchdog.is_some()
    }

    #[cfg(test)]
    pub(crate) const fn stats(&self) -> &FrameStats {
        &self.stats
    }

    pub(crate) fn updated(&mut self, took: Duration) {
        self.stats.record(Phase::Update, took);
        self.slow
            .observe(Phase::Update, took, self.budgets, 0, Instant::now());
    }

    /// Records a batch of samples, or hands back a stall to show.
    pub(crate) fn absorb(&mut self, message: PerfMsg, now: Instant) -> Option<Stall> {
        let samples = match message {
            PerfMsg::Frames(samples) => samples,
            PerfMsg::Stalled(stall) => return Some(stall),
            PerfMsg::Recheck => Vec::new(),
        };
        self.degrade.observe(&samples, self.budgets, now);
        for sample in samples {
            self.stats.record(sample.phase, sample.took);
        }
        if tracing::enabled!(target: "hn_code_gui::perf", tracing::Level::DEBUG) {
            for (phase, summary) in self.stats.summaries() {
                tracing::debug!(target: "hn_code_gui::perf", ?phase, ?summary, "recent frames");
            }
        }
        None
    }
}
