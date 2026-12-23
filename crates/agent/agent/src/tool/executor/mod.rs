//! The process executor of one call.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{fmt, path::Path};

use base::BoxFuture;
use exec::{
    ClosedNotice, CommandEnvironment, CommandExecutor, CommandRequest, CommandResult, ExecutionIo,
};

/// Runs a call's commands in the environment the call was admitted with, and lets its
/// supervisor learn when an abandoned one is gone.
pub struct CallExecutor<'a> {
    inner: &'a dyn CommandExecutor,
    closed: Option<ClosedNotice>,
    environment: CommandEnvironment,
}

impl<'a> CallExecutor<'a> {
    pub(super) const fn new(
        inner: &'a dyn CommandExecutor,
        closed: Option<ClosedNotice>,
        environment: CommandEnvironment,
    ) -> Self {
        Self {
            inner,
            closed,
            environment,
        }
    }

    /// Runs `request` with the call's environment in place of its own; see [`CommandExecutor::execute`] for results, deadlines and cancellation.
    ///
    /// # Errors
    ///
    /// As [`CommandExecutor::execute`]; [`exec::ErrorKind::EnvironmentChanged`] when the
    /// project got another environment before the start.
    pub fn execute<'b>(
        &'b self,
        root: &'b Path,
        request: CommandRequest,
        io: ExecutionIo<'b>,
    ) -> BoxFuture<'b, Result<CommandResult, exec::Error>> {
        let request = request.with_environment(self.environment.environment().clone());
        let io = io.with_launch_check(self.environment.launch_check());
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
            .field("environment", &self.environment)
            .finish_non_exhaustive()
    }
}
