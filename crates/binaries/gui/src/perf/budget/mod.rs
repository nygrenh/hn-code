//! How long each phase may take before it is logged.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Duration;

use super::Phase;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Budgets {
    rebuild: Duration,
    update: Duration,
    event: Duration,
    draw: Duration,
    frame_interval: Duration,
    stall_warn: Duration,
    stall_report: Duration,
}

impl Default for Budgets {
    fn default() -> Self {
        Self {
            rebuild: Duration::from_millis(8),
            update: Duration::from_millis(8),
            event: Duration::from_millis(4),
            draw: Duration::from_millis(8),
            frame_interval: Duration::from_millis(35),
            stall_warn: Duration::from_millis(250),
            stall_report: Duration::from_secs(1),
        }
    }
}

impl Budgets {
    /// Work running this long is logged while it runs.
    pub(crate) const fn stall_warn(self) -> Duration {
        self.stall_warn
    }

    /// A stall this long is shown to the user once it ends.
    pub(crate) const fn stall_report(self) -> Duration {
        self.stall_report
    }

    #[cfg(test)]
    pub(crate) fn with_stalls(warn: Duration, report: Duration) -> Self {
        Self {
            stall_warn: warn,
            stall_report: report,
            ..Self::default()
        }
    }

    /// `None` for view and layout, which are bounded together as a rebuild.
    pub(crate) const fn limit(self, phase: Phase) -> Option<Duration> {
        match phase {
            Phase::View | Phase::Layout => None,
            Phase::Update => Some(self.update),
            Phase::Rebuild => Some(self.rebuild),
            Phase::Event => Some(self.event),
            Phase::Draw => Some(self.draw),
            Phase::Interval => Some(self.frame_interval),
        }
    }
}
