//! Process-tree containment on the supported platforms.
use crate::prelude::*;

use std::process::ExitStatus;
use tokio::{
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
    time::Instant,
};

#[cfg(unix)]
use unix::ProcessGroup;
#[cfg(windows)]
use windows::ProcessGroup;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

/// The way termination was initiated and the direct child reaped.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopKind {
    /// The process group disappeared during the graceful stop interval.
    Terminated,
    /// Forced termination was sent and the direct child was reaped.
    Killed,
}

/// Owns the child and its containment guard together, including after a cancelled wait.
#[derive(Debug)]
pub struct ProcessTree {
    group: ProcessGroup,
    child: Child,
    exit: Option<ExitStatus>,
    stopped: Option<StopKind>,
}

impl ProcessTree {
    /// Spawns in a new containment scope with kill-on-drop enabled.
    /// # Errors
    /// Returns a process-tree error if spawn or containment fails.
    /// # Panics
    /// Never.
    pub fn spawn(command: &mut Command) -> Result<Self, Error> {
        let (child, group) = ProcessGroup::spawn(command)?;
        Ok(Self {
            group,
            child,
            exit: None,
            stopped: None,
        })
    }

    /// Takes the configured stdin pipe, if available.
    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.child.stdin.take()
    }

    /// Takes the configured stdout pipe, if available.
    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.child.stdout.take()
    }

    /// Takes the configured stderr pipe, if available.
    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.child.stderr.take()
    }

    /// Waits for the direct child and caches its exit status.
    /// The caller sets its deadline. Cancellation retains the child and guard.
    /// Descendants and pipes remain the caller's cleanup responsibility.
    /// # Errors
    /// [`ErrorKind::Cleanup`] when waiting fails; ownership stays with this tree.
    /// # Panics
    /// Never.
    pub async fn wait(&mut self) -> Result<ExitStatus, Error> {
        if let Some(exit) = self.exit {
            return Ok(exit);
        }
        let exit = self
            .child
            .wait()
            .await
            .map_err(|error| process_tree_err!(Cleanup, "failed to wait for process", error))?;
        self.exit = Some(exit);
        Ok(exit)
    }

    /// Returns the last observed direct-child status.
    pub const fn exit(&self) -> Option<ExitStatus> {
        self.exit
    }

    /// Reports whether the containment scope may still have members.
    /// A failed query conservatively counts as alive.
    pub fn alive(&self) -> bool {
        self.stopped != Some(StopKind::Terminated) && self.group.alive()
    }

    /// Stops remaining processes and reaps the direct child within an absolute deadline.
    /// Calling after natural exit also cleans up background descendants. On Unix forced
    /// termination means SIGKILL was sent and the direct child reaped. Callers requiring
    /// proof that the group is empty must also check [`Self::alive`].
    /// Cancellation retains the guard, which can be retried under the original deadline.
    /// # Errors
    /// [`ErrorKind::Cleanup`] if termination or reaping fails; ownership is retained.
    /// # Panics
    /// Never.
    pub async fn stop(
        &mut self,
        grace_end: Instant,
        cleanup_end: Instant,
    ) -> Result<StopKind, Error> {
        if let Some(kind) = self.stopped {
            return Ok(kind);
        }
        let kind = self
            .group
            .stop(&mut self.child, &mut self.exit, grace_end, cleanup_end)
            .await?;
        self.stopped = Some(kind);
        Ok(kind)
    }

    /// Disarms the guard after observing both a reaped leader and an empty scope.
    /// Returns whether those conditions were met.
    pub fn disarm_if_empty(&mut self) -> bool {
        if self.exit.is_some() && !self.alive() {
            self.group.disarm();
            self.stopped.get_or_insert(StopKind::Terminated);
            true
        } else {
            false
        }
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ProcessTree>();
};
