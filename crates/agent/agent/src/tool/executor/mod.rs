//! The process executor of one call.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{fmt, path::Path};

use base::BoxFuture;
use exec::{ClosedNotice, CommandExecutor, CommandRequest, CommandResult, ExecutionIo};

/// Runs a call's commands and lets its supervisor learn when an abandoned one is gone.
pub struct CallExecutor<'a> {
    inner: &'a dyn CommandExecutor,
    closed: Option<ClosedNotice>,
}

impl<'a> CallExecutor<'a> {
    pub(super) const fn new(inner: &'a dyn CommandExecutor, closed: Option<ClosedNotice>) -> Self {
        Self { inner, closed }
    }

    /// Runs `request`; see [`CommandExecutor::execute`] for results, deadlines and cancellation.
    ///
    /// # Errors
    ///
    /// As [`CommandExecutor::execute`].
    pub fn execute<'b>(
        &'b self,
        root: &'b Path,
        request: CommandRequest,
        io: ExecutionIo<'b>,
    ) -> BoxFuture<'b, Result<CommandResult, exec::Error>> {
        let io = match &self.closed {
            Some(closed) => io.with_closed_notice(closed.clone()),
            None => io,
        };
        self.inner.execute(root, request, io)
    }
}

impl fmt::Debug for CallExecutor<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CallExecutor")
            .field("closed_notice", &self.closed.is_some())
            .finish_non_exhaustive()
    }
}
