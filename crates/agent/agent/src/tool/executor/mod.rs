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

/// Names the session's scratch folder in the environment of a call's commands.
pub const SCRATCH_VARIABLE: &str = "HN_CODE_SCRATCH";

/// Runs a call's commands in the environment the call was admitted with, and lets its
/// supervisor learn when an abandoned one is gone.
pub struct CallExecutor<'a> {
    inner: &'a dyn CommandExecutor,
    closed: Option<ClosedNotice>,
    environment: CommandEnvironment,
    scratch: Option<&'a Path>,
}

impl<'a> CallExecutor<'a> {
    pub(super) const fn new(
        inner: &'a dyn CommandExecutor,
        closed: Option<ClosedNotice>,
        environment: CommandEnvironment,
        scratch: Option<&'a Path>,
    ) -> Self {
        Self {
            inner,
            closed,
            environment,
            scratch,
        }
    }

    /// Runs `request` with the call's environment in place of its own, plus
    /// [`SCRATCH_VARIABLE`]; see [`CommandExecutor::execute`] for results, deadlines and
    /// cancellation.
    ///
    /// # Errors
    ///
    /// As [`CommandExecutor::execute`]; [`exec::ErrorKind::EnvironmentChanged`] when the
    /// project got another environment before the start, [`exec::ErrorKind::InvalidRequest`]
    /// when the environment has no room for the variable.
    pub fn execute<'b>(
        &'b self,
        root: &'b Path,
        request: CommandRequest,
        io: ExecutionIo<'b>,
    ) -> BoxFuture<'b, Result<CommandResult, exec::Error>> {
        let mut environment = self.environment.environment().clone();
        if let Some(scratch) = self.scratch {
            environment = match environment.set(SCRATCH_VARIABLE, scratch) {
                Ok(environment) => environment,
                Err(error) => return Box::pin(std::future::ready(Err(error))),
            };
        }
        let request = request.with_environment(environment);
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
            .field("scratch", &self.scratch)
            .finish_non_exhaustive()
    }
}
