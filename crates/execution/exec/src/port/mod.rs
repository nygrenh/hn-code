//! The executor port and the output ports it writes to.
use crate::prelude::*;

use std::{fmt, path::Path, sync::Arc};

use base::BoxFuture;

use crate::LaunchCheck;

/// Which pipe a chunk came from.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OutputStream {
    /// Standard output.
    Stdout,
    /// Standard error.
    Stderr,
}

/// Durable full-output sink, normally a session spool. Open and object-safe.
///
/// Chunks of both streams arrive in read order. The caller owns the spool's lifetime:
/// it keeps the spool until the referencing record commits, then discards it.
pub trait OutputSpool: Send + Sync {
    /// Appends one chunk. A capped spool may drop bytes and report it in [`Self::publish`].
    ///
    /// # Errors
    /// [`ErrorKind::Spool`] on a write failure; the executor then stops the command.
    /// Dropping the future stops the wait only.
    fn append(&self, chunk: Vec<u8>) -> BoxFuture<'_, Result<(), Error>>;

    /// Publishes everything appended so far as a blob.
    ///
    /// # Errors
    /// [`ErrorKind::Spool`] on a storage failure; nothing is referenced yet, so the
    /// caller may retry or discard. Dropping the future leaves at most an unreferenced blob.
    fn publish(&self) -> BoxFuture<'_, Result<SpooledOutput, Error>>;
}

/// Receives live output for viewers. Open and object-safe.
pub trait OutputProgress: Send + Sync {
    /// Offers one chunk. Must not block and cannot fail: output is ephemeral and the
    /// result never depends on it.
    fn output(&self, stream: OutputStream, chunk: &[u8]);
}

/// Discards live output.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoProgress;

impl OutputProgress for NoProgress {
    fn output(&self, _stream: OutputStream, _chunk: &[u8]) {}
}

/// Called once no process of a failed or abandoned execution is left. `false` asks to be called again.
pub type ClosedNotice = Arc<dyn Fn() -> bool + Send + Sync>;

/// The per-call ports and cancellation of one execution.
#[derive(Clone)]
pub struct ExecutionIo<'a> {
    spool: &'a dyn OutputSpool,
    progress: &'a dyn OutputProgress,
    cancellation: CancellationToken,
    closed: Option<ClosedNotice>,
    launch: Option<LaunchCheck>,
}

impl<'a> ExecutionIo<'a> {
    /// Bundles the ports for one call.
    pub fn new(
        spool: &'a dyn OutputSpool,
        progress: &'a dyn OutputProgress,
        cancellation: CancellationToken,
    ) -> Self {
        Self {
            spool,
            progress,
            cancellation,
            closed: None,
            launch: None,
        }
    }

    /// Asks for `closed` if the execution fails or its future is dropped.
    ///
    /// The executor calls it once no process of the command is left or none was
    /// started, and again shortly after whenever it returns `false`.
    pub fn with_closed_notice(mut self, closed: ClosedNotice) -> Self {
        self.closed = Some(closed);
        self
    }

    /// Returns the notice for an abandoned execution, if one was asked for.
    pub const fn closed_notice(&self) -> Option<&ClosedNotice> {
        self.closed.as_ref()
    }

    /// Starts the command only if `check` answers true right before the start.
    pub fn with_launch_check(mut self, check: LaunchCheck) -> Self {
        self.launch = Some(check);
        self
    }

    /// Returns whether the command may start now. Asked after every wait.
    pub fn may_launch(&self) -> bool {
        self.launch.as_ref().is_none_or(|check| check())
    }

    /// Returns the full-output spool.
    pub fn spool(&self) -> &'a dyn OutputSpool {
        self.spool
    }

    /// Returns the live-output receiver.
    pub fn progress(&self) -> &'a dyn OutputProgress {
        self.progress
    }

    /// Returns the cancellation token.
    pub const fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }
}

impl fmt::Debug for ExecutionIo<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExecutionIo")
            .field("cancellation", &self.cancellation)
            .field("closed_notice", &self.closed.is_some())
            .field("launch_check", &self.launch.is_some())
            .finish_non_exhaustive()
    }
}

/// Runs bounded commands. Open and object-safe (`&dyn CommandExecutor`).
pub trait CommandExecutor: Send + Sync {
    /// Runs `request` in its directory below `root`, which must be an existing absolute
    /// directory, typically the project folder.
    ///
    /// Every byte of output goes to the spool and the progress receiver. When the output
    /// exceeds the request's preview limit the spool is published and the result carries
    /// its blob. The child gets a cleared environment plus the request's allowlist.
    ///
    /// # Errors
    /// - [`ErrorKind::InvalidDirectory`]: the directory is missing, not a directory, or
    ///   resolves outside `root`; nothing started.
    /// - [`ErrorKind::Spawn`] or [`ErrorKind::Unsupported`]: nothing started.
    /// - [`ErrorKind::EnvironmentChanged`]: [`ExecutionIo::may_launch`] refused right before
    ///   the start; nothing started.
    /// - [`ErrorKind::Spool`]: a spool write or publish failed; a started command was
    ///   stopped and reaped first.
    /// - [`ErrorKind::Io`] or [`ErrorKind::Cleanup`]: reading output or stopping the group
    ///   failed; the adapter documents what may still run.
    ///
    /// Timeout and cancellation are results, not errors.
    ///
    /// # Deadlines and cancellation
    /// The request timeout (capped by the adapter) covers the slot wait and the run.
    /// On timeout or cancellation the adapter stops the whole process group, reaps it and
    /// drains the pipes within its own kill-grace and drain bounds before returning. Dropping the future kills
    /// the group without waiting for confirmation; the notice of
    /// [`ExecutionIo::with_closed_notice`] confirms the end. Nothing is detached.
    ///
    /// # Panics
    /// Implementations must not panic on request, process, spool, timeout or cancellation
    /// failures.
    fn execute<'a>(
        &'a self,
        root: &'a Path,
        request: CommandRequest,
        io: ExecutionIo<'a>,
    ) -> BoxFuture<'a, Result<CommandResult, Error>>;
}
