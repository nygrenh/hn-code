//! Graceful close and failure exit (S3-1 §5.3, S3-3 §8.5).
use crate::prelude::*;

use tokio::{
    sync::oneshot,
    time::{Instant, sleep_until},
};
use turn_engine::{Outcome, TurnReport};

use super::{
    SessionActor, bounded_store, turn,
    workspace::{self, JobReport},
};

impl SessionActor {
    /// Stops claims, drains the child within `stop_drain_deadline`, records what still
    /// runs as `interrupted{shutdown}`, and releases the lease cleanly.
    pub(super) async fn close(mut self, waiters: Vec<oneshot::Sender<()>>) -> Result<(), Error> {
        let result = self.close_steps().await;
        if let Err(error) = result {
            return self.fail(error).await;
        }
        for waiter in waiters {
            let _gone = waiter.send(());
        }
        Ok(())
    }

    async fn close_steps(&mut self) -> Result<(), Error> {
        self.accepting = false;
        self.admission = None;
        let deadline = Instant::now() + self.config.parts().stop_drain_deadline;
        if let Some(child) = self.turn.as_ref() {
            child.owner.cancel();
        }
        if let Some(job) = self.job.as_ref() {
            job.owner.cancel();
        }
        let mut interrupted = false;
        // A title job has no outcome worth draining for: it is interrupted.
        if let Some(mut job) = self.background.take() {
            let _joined = job.owner.shutdown(deadline.into_std()).await;
            interrupted = true;
        }
        if let Some(child) = self.turn.as_ref() {
            let deadline = child.drain_deadline.unwrap_or(deadline);
            let report = self.drain_child(deadline).await?;
            if let Some(mut child) = self.turn.take() {
                let _joined = child.owner.shutdown(Instant::now().into_std()).await;
                let stopped = child.stop.is_some();
                match report {
                    // A real end, or a user Stop that drained, is recorded as such.
                    Some(report)
                        if stopped || !matches!(report.outcome, Outcome::Stopped { .. }) =>
                    {
                        let ended = self.path_of(&child, report);
                        self.complete(&child, ended).await?;
                    }
                    _ => interrupted = true,
                }
            }
        }
        if let Some(job) = self.job.as_ref() {
            let deadline = job.drain_deadline.unwrap_or(deadline);
            let report = self.drain_job(deadline).await?;
            if let Some(mut job) = self.job.take() {
                let _joined = job.owner.shutdown(Instant::now().into_std()).await;
                match report {
                    Some(report)
                        if job.stop.is_some()
                            || report.end != session::WorkspaceActionEnd::Stopped =>
                    {
                        self.finish_job(&job, report).await?;
                    }
                    // Kept until the interruption names its attempt.
                    _ => {
                        self.job = Some(job);
                        interrupted = true;
                    }
                }
            }
        }
        if interrupted {
            self.interrupt().await?;
        }
        self.job = None;
        self.active = None;
        bounded_store(
            self.config.parts().store_op_deadline,
            self.db.close_clean(&self.lease),
            "clean close failed",
        )
        .await?;
        self.publisher.closed();
        Ok(())
    }

    /// Serves the child until it reports or `deadline` passes.
    async fn drain_child(&mut self, deadline: Instant) -> Result<Option<TurnReport>, Error> {
        loop {
            tokio::select! {
                biased;
                Some(request) = self.child_rx.recv() => self.on_child(request).await?,
                report = turn::report(self.turn.as_mut()) => return Ok(report),
                () = sleep_until(deadline) => return Ok(None),
            }
        }
    }

    /// Serves the workspace job until it reports or `deadline` passes.
    async fn drain_job(&mut self, deadline: Instant) -> Result<Option<JobReport>, Error> {
        loop {
            tokio::select! {
                biased;
                Some(request) = self.child_rx.recv() => self.on_child(request).await?,
                report = workspace::job_report(self.job.as_mut()) => return Ok(report),
                () = sleep_until(deadline) => return Ok(None),
            }
        }
    }

    /// Aborts and joins the child, then returns the fatal error. The lease stays taken.
    pub(super) async fn fail(mut self, error: Error) -> Result<(), Error> {
        self.accepting = false;
        self.admission = None;
        if let Some(mut child) = self.turn.take() {
            let _report = child.owner.shutdown(Instant::now().into_std()).await;
        }
        if let Some(mut job) = self.job.take() {
            let _report = job.owner.shutdown(Instant::now().into_std()).await;
        }
        if let Some(mut job) = self.background.take() {
            let _report = job.owner.shutdown(Instant::now().into_std()).await;
        }
        Err(error)
    }
}
