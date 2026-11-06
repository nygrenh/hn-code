//! The outcome of a [`TaskOwner::shutdown`].
use crate::prelude::*;

/// What happened to each task during a [`TaskOwner::shutdown`].
#[derive(Debug, Default)]
pub struct ShutdownReport {
    pub(super) completed: usize,
    pub(super) aborted: Vec<&'static str>,
    pub(super) failures: Vec<Error>,
}

impl ShutdownReport {
    /// Returns how many tasks finished successfully during shutdown.
    pub fn completed(&self) -> usize {
        self.completed
    }

    /// Returns the names of tasks aborted after the deadline.
    pub fn aborted(&self) -> &[&'static str] {
        &self.aborted
    }

    /// Returns task failures and panics, including ones unreported before
    /// shutdown began.
    pub fn failures(&self) -> &[Error] {
        &self.failures
    }

    /// Returns whether no task failed and none had to be aborted.
    pub fn is_clean(&self) -> bool {
        self.aborted.is_empty() && self.failures.is_empty()
    }

    /// Converts the report into a result.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::ShutdownUnclean`] when any task failed or was
    /// aborted; its source is the first failure, if any.
    pub fn into_result(self) -> Result<(), Error> {
        if self.is_clean() {
            return Ok(());
        }
        let failed = self.failures.len();
        let aborted = self.aborted.len();
        let message = "task owner shutdown was unclean";
        match self.failures.into_iter().next() {
            Some(first) => Err(runtime_err!(
                ShutdownUnclean { failed, aborted },
                message,
                first.into_source(),
            )),
            None => Err(runtime_err!(ShutdownUnclean { failed, aborted }, message)),
        }
    }
}
