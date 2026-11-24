//! Executor limits.
use crate::prelude::*;

use std::time::Duration;

/// Limits of a [`LocalExecutor`]; validated by [`LocalExecutor::new`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalExecutorConfig {
    max_processes: usize,
    max_timeout: Duration,
    kill_grace: Duration,
    drain_deadline: Duration,
    spool_deadline: Duration,
}

impl Default for LocalExecutorConfig {
    /// The S3 defaults for `max_processes`, `tool_deadline_max` and `tool_kill_grace`.
    fn default() -> Self {
        Self {
            max_processes: 8,
            max_timeout: Duration::from_secs(30 * 60),
            kill_grace: Duration::from_secs(3),
            drain_deadline: Duration::from_secs(2),
            spool_deadline: Duration::from_secs(10),
        }
    }
}

impl LocalExecutorConfig {
    /// Sets the number of concurrent processes (the `process` resource).
    #[must_use]
    pub const fn with_max_processes(mut self, count: usize) -> Self {
        self.max_processes = count;
        self
    }

    /// Caps every request timeout.
    #[must_use]
    pub const fn with_max_timeout(mut self, timeout: Duration) -> Self {
        self.max_timeout = timeout;
        self
    }

    /// Sets how long a group has between SIGTERM and SIGKILL; unused on Windows.
    #[must_use]
    pub const fn with_kill_grace(mut self, grace: Duration) -> Self {
        self.kill_grace = grace;
        self
    }

    /// Sets how long the pipes may stay open after the group was stopped.
    #[must_use]
    pub const fn with_drain_deadline(mut self, deadline: Duration) -> Self {
        self.drain_deadline = deadline;
        self
    }

    /// Bounds publishing the spool after the run.
    #[must_use]
    pub const fn with_spool_deadline(mut self, deadline: Duration) -> Self {
        self.spool_deadline = deadline;
        self
    }

    /// Returns the number of concurrent processes.
    pub const fn max_processes(&self) -> usize {
        self.max_processes
    }

    /// Returns the request timeout cap.
    pub const fn max_timeout(&self) -> Duration {
        self.max_timeout
    }

    /// Returns the SIGTERM-to-SIGKILL grace.
    pub const fn kill_grace(&self) -> Duration {
        self.kill_grace
    }

    /// Returns the pipe drain bound.
    pub const fn drain_deadline(&self) -> Duration {
        self.drain_deadline
    }

    /// Returns the spool publish bound.
    pub const fn spool_deadline(&self) -> Duration {
        self.spool_deadline
    }

    pub(crate) fn validate(&self) -> Result<(), Error> {
        if self.max_processes == 0
            || self.max_timeout.is_zero()
            || self.kill_grace.is_zero()
            || self.drain_deadline.is_zero()
            || self.spool_deadline.is_zero()
        {
            return Err(exec_local_err!(
                InvalidConfiguration,
                "executor limits must be positive"
            ));
        }
        Ok(())
    }
}
