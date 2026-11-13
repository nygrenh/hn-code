//! Deadline and cancellation for one workspace operation.
use crate::prelude::*;

use runtime_base::CancellationToken;
use std::time::{Duration, Instant};

/// The deadline and cancellation signal one [`crate::Workspace`] call honours.
///
/// The deadline covers the whole call, including every git child it starts and
/// the drain of a terminated child. Clones share the cancellation signal.
#[derive(Clone, Debug)]
pub struct OperationControl {
    deadline: Instant,
    cancellation: CancellationToken,
}

impl OperationControl {
    /// Creates control from an absolute deadline and a cancellation token.
    pub const fn new(deadline: Instant, cancellation: CancellationToken) -> Self {
        Self {
            deadline,
            cancellation,
        }
    }

    /// Creates control whose deadline is `timeout` from now.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] on `timeout` when it is zero or the
    /// deadline overflows the clock. No side effects.
    pub fn with_timeout(timeout: Duration, cancellation: CancellationToken) -> Result<Self, Error> {
        if timeout.is_zero() {
            return Err(worktree_err!(
                InvalidRequest { field: "timeout" },
                "operation timeout must be positive"
            ));
        }
        let deadline = Instant::now().checked_add(timeout).ok_or_else(|| {
            worktree_err!(
                InvalidRequest { field: "timeout" },
                "operation timeout is too large"
            )
        })?;
        Ok(Self::new(deadline, cancellation))
    }

    /// Returns the absolute deadline.
    pub const fn deadline(&self) -> Instant {
        self.deadline
    }

    /// Returns the cancellation token.
    pub const fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }

    /// Returns whether cancellation was requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancellation.is_cancelled()
    }

    /// Returns the time left before the deadline, or `None` once it has passed.
    pub fn remaining(&self) -> Option<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
    }

    /// Fails fast when the operation is already cancelled or past its deadline.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Cancelled`] or [`ErrorKind::Timeout`]. No side effects.
    pub fn check(&self) -> Result<(), Error> {
        if self.is_cancelled() {
            return Err(worktree_err!(
                Cancelled,
                "workspace operation was cancelled"
            ));
        }
        if self.remaining().is_none() {
            return Err(worktree_err!(Timeout, "workspace operation timed out"));
        }
        Ok(())
    }
}
