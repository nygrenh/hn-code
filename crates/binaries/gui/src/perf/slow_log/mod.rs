//! Rate-limited warnings for phases over budget.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::{Duration, Instant};

use super::{Budgets, Phase};

pub(crate) const INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
pub(crate) struct SlowLog {
    last: Option<Instant>,
    suppressed: u32,
}

impl SlowLog {
    /// Logs `took` if over budget; returns how many were suppressed before a logged one.
    pub(crate) fn observe(
        &mut self,
        phase: Phase,
        took: Duration,
        budgets: Budgets,
        rows_built: u64,
        now: Instant,
    ) -> Option<u32> {
        tracing::trace!(target: "hn_code_gui::perf", ?phase, ?took, "sample");
        let budget = budgets.limit(phase).filter(|budget| took > *budget)?;
        if self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) < INTERVAL)
        {
            self.suppressed = self.suppressed.saturating_add(1);
            return None;
        }
        let suppressed = std::mem::take(&mut self.suppressed);
        self.last = Some(now);
        tracing::warn!(
            target: "hn_code_gui::perf",
            ?phase,
            ms = took.as_secs_f64() * 1e3,
            budget_ms = budget.as_secs_f64() * 1e3,
            rows_built,
            suppressed,
            "slow ui phase"
        );
        Some(suppressed)
    }
}
