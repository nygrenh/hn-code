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
}

impl Default for Budgets {
    fn default() -> Self {
        Self {
            rebuild: Duration::from_millis(8),
            update: Duration::from_millis(8),
            event: Duration::from_millis(4),
            draw: Duration::from_millis(8),
            frame_interval: Duration::from_millis(33),
        }
    }
}

impl Budgets {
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
