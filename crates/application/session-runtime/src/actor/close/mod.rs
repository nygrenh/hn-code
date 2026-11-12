//! Graceful close and failure exit (S3-1 §5.3, S3-3 §8.5).
use crate::prelude::*;

use tokio::{
    sync::oneshot,
    time::{Instant, sleep_until, timeout},
};
use turn_engine::{Outcome, TurnReport};

use super::{SessionActor, turn};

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
        if let Some(child) = self.turn.as_mut() {
            child.owner.cancel();
            let deadline = child
                .drain_deadline
                .unwrap_or_else(|| Instant::now() + self.config.parts().stop_drain_deadline);
            let report = self.drain_child(deadline).await?;
            let Some(mut child) = self.turn.take() else {
                return Ok(());
            };
            let _joined = child.owner.shutdown(Instant::now().into_std()).await;
            let stopped = child.stop.is_some();
            match report {
                // A real end, or a user Stop that drained, is recorded as such.
                Some(report) if stopped || !matches!(report.outcome, Outcome::Stopped { .. }) => {
                    let ended = self.path_of(&child, report);
                    self.complete(&child, ended).await?;
                }
                _ => self.interrupt().await?,
            }
        }
        timeout(
            self.config.parts().store_op_deadline,
            self.db.close_clean(&self.lease),
        )
        .await
        .map_err(|_elapsed| Error::timeout())?
        .map_err(|source| Error::session(source, "clean close failed"))?;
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

    /// Aborts and joins the child, then returns the fatal error. The lease stays taken.
    pub(super) async fn fail(mut self, error: Error) -> Result<(), Error> {
        self.accepting = false;
        self.admission = None;
        if let Some(mut child) = self.turn.take() {
            let _report = child.owner.shutdown(Instant::now().into_std()).await;
        }
        Err(error)
    }
}
