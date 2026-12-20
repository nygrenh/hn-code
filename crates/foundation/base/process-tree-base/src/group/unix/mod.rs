//! Process-group signalling: SIGTERM, grace, SIGKILL, and kill on drop.
use crate::prelude::*;

use std::{process::ExitStatus, time::Duration};

use rustix::{
    io::Errno,
    process::{Pid, Signal, kill_process_group, test_kill_process_group},
};
use tokio::{
    process::{Child, Command},
    time::Instant,
};

/// How often a stopping group is checked for remaining members.
const POLL: Duration = Duration::from_millis(10);

/// The group a spawned child leads. Dropped while armed, it sends SIGKILL to the group.
#[derive(Debug)]
pub(super) struct ProcessGroup {
    pid: Pid,
    armed: bool,
}

impl ProcessGroup {
    /// Spawns `command` as the leader of a new process group.
    ///
    /// # Errors
    /// Returns a process-tree error when spawn or containment fails.
    /// # Panics
    /// Never.
    pub(super) fn spawn(command: &mut Command) -> Result<(Child, Self), Error> {
        let child = command
            .kill_on_drop(true)
            .process_group(0)
            .spawn()
            .map_err(|error| process_tree_err!(Spawn, "failed to start command", error))?;
        let group = Self::of(&child)?;
        Ok((child, group))
    }

    /// Takes the group of a child spawned with `process_group(0)`.
    fn of(child: &Child) -> Result<Self, Error> {
        let pid = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(Pid::from_raw)
            .ok_or_else(|| process_tree_err!(Internal, "spawned child has no process id"))?;
        Ok(Self { pid, armed: true })
    }

    /// Reports whether any member, including an unreaped zombie leader, remains.
    pub(super) fn alive(&self) -> bool {
        !matches!(test_kill_process_group(self.pid), Err(Errno::SRCH))
    }

    /// Stops the group as described in the crate docs and reaps the direct child.
    ///
    /// The grace ends at `grace_end`, and reaping must finish by `cleanup_end`.
    /// `exit` receives the direct child's status. Cancellation while awaiting leaves
    /// the guard armed so its owner can retry under the original cleanup deadline.
    ///
    /// # Errors
    /// [`ErrorKind::Cleanup`] if signalling or reaping fails. The guard stays armed.
    /// # Panics
    /// Never.
    pub(super) async fn stop(
        &mut self,
        child: &mut Child,
        exit: &mut Option<ExitStatus>,
        grace_end: Instant,
        cleanup_end: Instant,
    ) -> Result<StopKind, Error> {
        self.signal(Signal::TERM)?;
        let grace_end = grace_end.min(cleanup_end);
        loop {
            if exit.is_some() && !self.alive() {
                self.armed = false;
                return Ok(StopKind::Terminated);
            }
            if Instant::now() >= grace_end {
                break;
            }
            tokio::select! {
                status = child.wait(), if exit.is_none() => {
                    *exit = Some(status.map_err(|error| {
                        process_tree_err!(Cleanup, "failed to reap command", error)
                    })?);
                }
                () = tokio::time::sleep_until((Instant::now() + POLL).min(grace_end)) => {}
            }
        }
        self.signal(Signal::KILL)?;
        if exit.is_none() {
            let status = tokio::time::timeout_at(cleanup_end, child.wait())
                .await
                .map_err(|error| {
                    process_tree_err!(Cleanup, "killed command was not reaped", error)
                })?
                .map_err(|error| process_tree_err!(Cleanup, "failed to reap command", error))?;
            *exit = Some(status);
        }
        // SIGKILL cannot be ignored; orphaned members are reaped by init.
        self.armed = false;
        Ok(StopKind::Killed)
    }

    /// Marks the group as empty so drop sends nothing.
    pub(super) fn disarm(&mut self) {
        self.armed = false;
    }

    fn signal(&self, signal: Signal) -> Result<(), Error> {
        match kill_process_group(self.pid, signal) {
            Ok(()) | Err(Errno::SRCH) => Ok(()),
            Err(error) => Err(process_tree_err!(
                Cleanup,
                "failed to signal command process group",
                std::io::Error::from(error)
            )),
        }
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if self.armed {
            // Best effort on an abandoned run; Tokio's kill_on_drop also kills and reaps the child.
            kill_process_group(self.pid, Signal::KILL).unwrap_or_default();
        }
    }
}
