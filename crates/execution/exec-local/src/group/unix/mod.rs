//! Process-group signalling: SIGTERM, grace, SIGKILL, and kill on drop.
use crate::prelude::*;

use std::{process::ExitStatus, time::Duration};

use exec::Termination;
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
pub(crate) struct ProcessGroup {
    pid: Pid,
    armed: bool,
}

impl ProcessGroup {
    /// Spawns `command` as the leader of a new process group.
    pub(crate) fn spawn(command: &mut Command) -> Result<(Child, Self), Error> {
        let child = command
            .process_group(0)
            .spawn()
            .map_err(|error| exec_local_err!(Spawn, "failed to start command", error))?;
        let group = Self::of(&child)?;
        Ok((child, group))
    }

    /// Takes the group of a child spawned with `process_group(0)`.
    fn of(child: &Child) -> Result<Self, Error> {
        let pid = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(Pid::from_raw)
            .ok_or_else(|| exec_local_err!(Internal, "spawned child has no process id"))?;
        Ok(Self { pid, armed: true })
    }

    /// Reports whether any member, including an unreaped zombie leader, remains.
    pub(crate) fn alive(&self) -> bool {
        !matches!(test_kill_process_group(self.pid), Err(Errno::SRCH))
    }

    /// Stops the group as described in the crate docs and reaps the direct child.
    ///
    /// Waits at most `grace` plus `reap`; `exit` receives the child's status.
    pub(crate) async fn stop(
        &mut self,
        child: &mut Child,
        exit: &mut Option<ExitStatus>,
        grace: Duration,
        reap: Duration,
    ) -> Result<Termination, Error> {
        self.signal(Signal::TERM)?;
        let grace_end = Instant::now() + grace;
        loop {
            if exit.is_some() && !self.alive() {
                self.armed = false;
                return Ok(Termination::Terminated);
            }
            if Instant::now() >= grace_end {
                break;
            }
            tokio::select! {
                status = child.wait(), if exit.is_none() => {
                    *exit = Some(status.map_err(|error| {
                        exec_local_err!(Cleanup, "failed to reap command", error)
                    })?);
                }
                () = tokio::time::sleep(POLL) => {}
            }
        }
        self.signal(Signal::KILL)?;
        if exit.is_none() {
            let status = tokio::time::timeout(reap, child.wait())
                .await
                .map_err(|error| exec_local_err!(Cleanup, "killed command was not reaped", error))?
                .map_err(|error| exec_local_err!(Cleanup, "failed to reap command", error))?;
            *exit = Some(status);
        }
        // SIGKILL cannot be ignored; orphaned members are reaped by init.
        self.armed = false;
        Ok(Termination::Killed)
    }

    /// Marks the group as empty so drop sends nothing.
    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }

    fn signal(&self, signal: Signal) -> Result<(), Error> {
        match kill_process_group(self.pid, signal) {
            Ok(()) | Err(Errno::SRCH) => Ok(()),
            Err(error) => Err(exec_local_err!(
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
