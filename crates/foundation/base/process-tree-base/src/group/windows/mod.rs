//! Job object containment: terminate on stop, kill on drop.
use crate::prelude::*;

use std::{process::ExitStatus, time::Duration};

use crate::Job;
use tokio::{
    process::{Child, Command},
    time::Instant,
};

/// How often a stopping job is checked for remaining processes.
const POLL: Duration = Duration::from_millis(10);

/// The job a spawned child and its descendants run in; dropping it kills them.
#[derive(Debug)]
pub(super) struct ProcessGroup {
    job: Job,
}

impl ProcessGroup {
    /// Spawns `command` inside a new job; no code of it runs outside the job.
    ///
    /// # Errors
    /// Returns a process-tree error when spawn or containment fails.
    /// # Panics
    /// Never.
    pub(super) fn spawn(command: &mut Command) -> Result<(Child, Self), Error> {
        let (child, job) = crate::spawn(command.kill_on_drop(true))?;
        Ok((child, Self { job }))
    }

    /// Reports whether any process remains; a failed query counts as alive.
    pub(super) fn alive(&self) -> bool {
        !matches!(self.job.active_processes(), Ok(0))
    }

    /// Terminates the job at once and reaps the direct child.
    ///
    /// Windows has no SIGTERM. The grace deadline is unused; both child reaping
    /// and job emptying must finish by `cleanup_end`. Cancellation leaves the job
    /// owned by the guard and permits retry under the original deadline.
    ///
    /// # Errors
    /// [`ErrorKind::Cleanup`] if termination, reaping or the job query fails.
    /// # Panics
    /// Never.
    pub(super) async fn stop(
        &mut self,
        child: &mut Child,
        exit: &mut Option<ExitStatus>,
        _grace_end: Instant,
        cleanup_end: Instant,
    ) -> Result<StopKind, Error> {
        self.job.terminate().map_err(|error| {
            process_tree_err!(Cleanup, "failed to terminate command job", error)
        })?;
        if exit.is_none() {
            let status = tokio::time::timeout_at(cleanup_end, child.wait())
                .await
                .map_err(|error| {
                    process_tree_err!(Cleanup, "killed command was not reaped", error)
                })?
                .map_err(|error| process_tree_err!(Cleanup, "failed to reap command", error))?;
            *exit = Some(status);
        }
        loop {
            let active = self.job.active_processes().map_err(|error| {
                process_tree_err!(Cleanup, "failed to query command job", error)
            })?;
            if active == 0 {
                return Ok(StopKind::Killed);
            }
            if Instant::now() >= cleanup_end {
                return Err(process_tree_err!(
                    Cleanup,
                    "command processes outlived job termination"
                ));
            }
            tokio::time::sleep_until((Instant::now() + POLL).min(cleanup_end)).await;
        }
    }

    /// Nothing to do: dropping an empty job kills nothing.
    pub(super) const fn disarm(&mut self) {}
}
