//! Graceful close and failure exit (S3-1 §5.3, S3-3 §8.5).
use crate::prelude::*;

use observe_base::tracing::warn;
use tokio::{
    sync::oneshot,
    time::{Instant, sleep_until, timeout_at},
};
use turn_engine::Outcome;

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
        self.usage.shutdown().await;
        let deadline = Instant::now() + self.config.parts().stop_drain_deadline;
        if let Some(child) = self.turn.as_ref() {
            child.owner.cancel();
        }
        if let Some(child) = self.summary.as_ref() {
            child.owner.cancel();
        }
        if let Some(job) = self.job.as_ref() {
            job.owner.cancel();
        }
        // A title job has no outcome worth draining for: it is interrupted.
        if let Some(mut job) = self.background.take() {
            let _joined = job.owner.shutdown(deadline.into_std()).await;
        }
        if let Some(child) = self.turn.as_ref() {
            let deadline = child.drain_deadline.unwrap_or(deadline);
            let report = self.drain_child(deadline).await?;
            if let Some(mut child) = self.turn.take() {
                let _joined = child.owner.shutdown(Instant::now().into_std()).await;
                let stopped = child.stop.is_some();
                // A real end, or a user Stop that drained, is recorded as such.
                if let Some(report) = report
                    && (stopped || !matches!(report.turn.outcome, Outcome::Stopped { .. }))
                {
                    let ended = self.ended_of(&child, report);
                    self.complete(&child, ended).await?;
                }
            }
        }
        self.close_summary(deadline).await?;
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
                    _ => self.job = Some(job),
                }
            }
        }
        // Covers an item claimed whose child never started.
        self.interrupt().await?;
        self.job = None;
        self.active = None;
        let operations = self.ports.operations.clone();
        if timeout_at(deadline, operations.wait_idle()).await.is_ok() {
            bounded_store(
                self.config.parts().store_op_deadline,
                self.db.close_clean(&self.lease),
                "clean close failed",
            )
            .await?;
        } else {
            // The lease stays taken, so the next open never sees a clean close.
            warn!("session closed while physical work remains");
        }
        self.publisher.closed();
        Ok(())
    }

    /// Serves the child until it reports or `deadline` passes.
    async fn drain_child(&mut self, deadline: Instant) -> Result<Option<turn::ChildReport>, Error> {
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
        if let Some(mut child) = self.summary.take() {
            let _report = child.owner.shutdown(Instant::now().into_std()).await;
        }
        if let Some(mut job) = self.job.take() {
            let _report = job.owner.shutdown(Instant::now().into_std()).await;
        }
        if let Some(mut job) = self.background.take() {
            let _report = job.owner.shutdown(Instant::now().into_std()).await;
        }
        self.usage.shutdown().await;
        Err(error)
    }
}
