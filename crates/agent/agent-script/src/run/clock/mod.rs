//! The master's own clock of a script's computing time.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::time::Duration;

use tokio::time::Instant;

/// Counts only while the helper computes, across all of its resumptions.
///
/// The helper stops itself at its allowance; the grace, spent once per script,
/// is for native code that cannot check the time. Then the helper is killed.
#[derive(Clone, Copy, Debug)]
pub(super) struct ComputeClock {
    left: Duration,
    since: Option<Instant>,
}

impl ComputeClock {
    pub(super) const fn new(allowance: Duration, grace: Duration) -> Self {
        Self {
            left: allowance.saturating_add(grace),
            since: None,
        }
    }

    pub(super) fn start(&mut self) {
        self.since.get_or_insert_with(Instant::now);
    }

    pub(super) fn pause(&mut self) {
        if let Some(since) = self.since.take() {
            self.left = self.left.saturating_sub(since.elapsed());
        }
    }

    /// Returns when the helper must be killed, or `None` while it waits for the host.
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.since.map(|since| since + self.left)
    }
}
