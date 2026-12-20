//! Results of a measured blocking call and pool load snapshots.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use std::time::Duration;

/// The output of blocking work and how long its call waited for a worker.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Measured<T> {
    value: T,
    queue_wait: Duration,
}

impl<T> Measured<T> {
    pub(super) const fn new(value: T, queue_wait: Duration) -> Self {
        Self { value, queue_wait }
    }

    /// Returns the work's output.
    pub fn into_value(self) -> T {
        self.value
    }

    /// Borrows the work's output.
    pub const fn value(&self) -> &T {
        &self.value
    }

    /// Returns the time spent waiting for a worker, before the work started.
    pub const fn queue_wait(&self) -> Duration {
        self.queue_wait
    }
}

/// A snapshot of a pool's load.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PoolStats {
    workers: usize,
    busy: usize,
    waiting: usize,
}

impl PoolStats {
    pub(super) const fn new(workers: usize, busy: usize, waiting: usize) -> Self {
        Self {
            workers,
            busy,
            waiting,
        }
    }

    /// Returns the number of workers.
    pub const fn workers(self) -> usize {
        self.workers
    }

    /// Returns the number of workers running a job.
    pub const fn busy(self) -> usize {
        self.busy
    }

    /// Returns the number of calls waiting for a worker.
    pub const fn waiting(self) -> usize {
        self.waiting
    }
}
