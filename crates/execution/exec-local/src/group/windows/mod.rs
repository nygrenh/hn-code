//! Job object containment: terminate on stop, kill on drop.
use crate::prelude::*;

use std::{process::ExitStatus, time::Duration};

use exec::Termination;
use process_tree_base::Job;
use tokio::{
    process::{Child, Command},
    time::Instant,
};

/// How often a stopping job is checked for remaining processes.
const POLL: Duration = Duration::from_millis(10);

/// The job a spawned child and its descendants run in; dropping it kills them.
pub(crate) struct ProcessGroup {
    job: Job,
}

impl ProcessGroup {
    /// Spawns `command` inside a new job; no code of it runs outside the job.
    pub(crate) fn spawn(command: &mut Command) -> Result<(Child, Self), Error> {
        let (child, job) = process_tree_base::spawn(command).map_err(|error| {
            let message = if error.kind() == process_tree_base::ErrorKind::Spawn {
                "failed to start command"
            } else {
                "failed to contain command in a job"
            };
            exec_local_err!(Spawn, message, error)
        })?;
        Ok((child, Self { job }))
    }

    /// Reports whether any process remains; a failed query counts as alive.
    pub(crate) fn alive(&self) -> bool {
        !matches!(self.job.active_processes(), Ok(0))
    }

    /// Terminates the job at once and reaps the direct child.
    ///
    /// Windows has no SIGTERM, so `grace` is unused and the result is always
    /// [`Termination::Killed`]. Waits at most `reap` for the child and again for the
    /// job to empty; `exit` receives the child's status.
    pub(crate) async fn stop(
        &mut self,
        child: &mut Child,
        exit: &mut Option<ExitStatus>,
        _grace: Duration,
        reap: Duration,
    ) -> Result<Termination, Error> {
        self.job
            .terminate()
            .map_err(|error| exec_local_err!(Cleanup, "failed to terminate command job", error))?;
        if exit.is_none() {
            let status = tokio::time::timeout(reap, child.wait())
                .await
                .map_err(|error| exec_local_err!(Cleanup, "killed command was not reaped", error))?
                .map_err(|error| exec_local_err!(Cleanup, "failed to reap command", error))?;
            *exit = Some(status);
        }
        let empty_by = Instant::now() + reap;
        loop {
            let active = self
                .job
                .active_processes()
                .map_err(|error| exec_local_err!(Cleanup, "failed to query command job", error))?;
            if active == 0 {
                return Ok(Termination::Killed);
            }
            if Instant::now() >= empty_by {
                return Err(exec_local_err!(
                    Cleanup,
                    "command processes outlived job termination"
                ));
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// Nothing to do: dropping an empty job kills nothing.
    pub(crate) const fn disarm(&mut self) {}
}
