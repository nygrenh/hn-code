//! Capacity limits for [`BlockingPool`].
use crate::prelude::*;

use std::num::NonZeroUsize;

use ::tokio::sync::Semaphore;

/// Validated worker and queue bounds for a [`BlockingPool`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BlockingPoolLimits {
    workers: NonZeroUsize,
    queued: usize,
}

impl BlockingPoolLimits {
    /// 16 workers and 256 queued jobs.
    pub const DEFAULT: Self = Self {
        workers: NonZeroUsize::MIN.saturating_add(15),
        queued: 256,
    };

    /// Creates limits of `workers` concurrent jobs and `queued` waiting jobs.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidLimits`] when `workers` exceeds `u32::MAX`
    /// or `workers + queued` exceeds the Tokio semaphore permit limit.
    pub fn new(workers: NonZeroUsize, queued: usize) -> Result<Self, Error> {
        workers
            .get()
            .checked_add(queued)
            .filter(|total| *total <= Semaphore::MAX_PERMITS)
            .filter(|_| u32::try_from(workers.get()).is_ok())
            .map(|_| Self { workers, queued })
            .ok_or_else(|| runtime_err!(InvalidLimits, "blocking pool limits are too large"))
    }

    /// Returns the number of jobs that may run at once.
    pub const fn workers(self) -> NonZeroUsize {
        self.workers
    }

    /// Returns the number of jobs that may wait for a worker.
    pub const fn queued(self) -> usize {
        self.queued
    }

    pub(super) const fn admitted(self) -> usize {
        // `new` and `DEFAULT` keep the sum within the permit limit.
        self.workers.get() + self.queued
    }

    pub(super) fn workers_u32(self) -> u32 {
        // `new` and `DEFAULT` keep `workers` within u32.
        u32::try_from(self.workers.get()).unwrap_or(u32::MAX)
    }
}

impl Default for BlockingPoolLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}
