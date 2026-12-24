//! The actor loop: `select! biased` over shutdown, control, children, timers, work.
use crate::prelude::*;

use tokio::time::{Instant, sleep_until};

use crate::handle::{Control, Work};

use super::{SessionActor, background, summary, turn, workspace};

impl SessionActor {
    /// Runs the actor until shutdown, a closed handle set, or a fatal error.
    ///
    /// Priority per step: cancellation, the control inbox, child requests and results,
    /// the drain timer, the work inbox, then a scheduling pass. Every branch ends with
    /// at most one store transaction followed by publication.
    ///
    /// Before the first step it collects unregistered aged blobs, checking at most
    /// `blob_gc_lookups_on_open` digests within `blob_gc_open_deadline`; requests queue
    /// meanwhile, cancellation ends it at once, and expiry or a failure is only logged.
    ///
    /// # Errors
    ///
    /// The fatal error that stopped it: `FenceLost` (another actor took the lease; do
    /// not restart), `Timeout` past `store_op_deadline`, or a `Session` store kind. The
    /// child is aborted and joined first; the lease is left for the next open to recover.
    ///
    /// # Cancellation
    ///
    /// Cancel the parent token for a graceful shutdown: running items drain within
    /// `stop_drain_deadline`, are recorded `interrupted{shutdown}`, and the lease is
    /// released cleanly. Dropping this future instead aborts the child via its owner
    /// and leaves recovery to the next open.
    pub async fn run(mut self) -> Result<(), Error> {
        self.collect_on_open().await;
        match self.drive().await {
            Ok(waiters) => Box::pin(self.close(waiters)).await,
            // A cancel racing a step refuses the next child: a shutdown, not a fault.
            Err(error) if self.token.is_cancelled() && error.is_spawn_refused() => {
                Box::pin(self.close(Vec::new())).await
            }
            Err(error) => self.fail(error).await,
        }
    }

    /// Returns the shutdown waiters once the actor should close.
    async fn drive(&mut self) -> Result<Vec<tokio::sync::oneshot::Sender<()>>, Error> {
        loop {
            // Read first: a closure during scheduling must wake the next pass.
            let closures = self.ports.operations.closures();
            self.schedule().await?;
            let drain = self.turn.as_ref().and_then(|child| child.drain_deadline);
            let job_drain = self.job.as_ref().and_then(|job| job.drain_deadline);
            let approval = self.approval_deadline();
            tokio::select! {
                biased;
                () = self.token.cancelled() => return Ok(Vec::new()),
                control = self.control.recv() => match control {
                    None => return Ok(Vec::new()),
                    Some(Control::Shutdown(waiter)) => return Ok(vec![waiter]),
                    Some(control) => self.on_control(control).await?,
                },
                Some(request) = self.child_rx.recv() => self.on_child(request).await?,
                report = turn::report(self.turn.as_mut()) => self.on_turn_report(report).await?,
                report = summary::summary_report(self.summary.as_mut()) => {
                    self.on_summary_report(report).await?;
                }
                report = workspace::job_report(self.job.as_mut()) => {
                    self.on_job_report(report).await?;
                }
                report = background::background_report(self.background.as_mut()) => {
                    self.on_background_report(report).await?;
                }
                admitted = turn::admitted(self.admission.as_mut()) => {
                    self.on_admitted(admitted).await?;
                }
                () = self.ports.operations.closed_since(closures) => {
                    if self.turn.is_none() && self.job.is_none() && !self.ports.operations.is_active() {
                        self.discard_spools(&[]).await;
                    }
                },
                () = self.live.spill_wanted() => self.flush_spills().await,
                () = sleep_until(drain.unwrap_or_else(Instant::now)), if drain.is_some() => {
                    self.on_drain_timeout().await?;
                }
                () = sleep_until(job_drain.unwrap_or_else(Instant::now)), if job_drain.is_some() => {
                    self.on_job_drain_timeout().await?;
                }
                () = sleep_until(approval.unwrap_or_else(Instant::now)), if approval.is_some() => {
                    self.on_approval_timeout().await?;
                }
                Some(work) = self.work.recv(), if self.accepting => match work {
                    Work::Enqueue(request, reply) => {
                        let result = self.enqueue(request).await;
                        respond(reply, result)?;
                    }
                    Work::Retry(request, reply) => {
                        let result = self.retry(request).await;
                        respond(reply, result)?;
                    }
                },
            }
        }
    }
}

/// Sends a reply; a fatal error stops the actor after the requester heard of it.
pub(super) fn respond<T>(
    reply: tokio::sync::oneshot::Sender<Result<T, Error>>,
    result: Result<T, Error>,
) -> Result<(), Error> {
    match result {
        Err(error) if error.is_fatal() => {
            // The requester may have gone; the actor stops either way.
            let _gone = reply.send(Err(Error::unavailable()));
            Err(error)
        }
        result => {
            let _gone = reply.send(result);
            Ok(())
        }
    }
}
