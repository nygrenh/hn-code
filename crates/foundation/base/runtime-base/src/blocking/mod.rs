//! Bounded isolation for blocking work.
use crate::prelude::*;

use std::{
    fmt,
    future::{Future, poll_fn},
    pin::pin,
    sync::Arc,
    task::Poll,
    time::{Duration, Instant},
};

use ::tokio::{
    runtime::Handle,
    sync::{OwnedSemaphorePermit, Semaphore, TryAcquireError},
};

pub use limits::BlockingPoolLimits;
pub use measured::{Measured, PoolStats};

mod limits;
mod measured;

/// Runs blocking filesystem, process and CPU work off the async executor.
///
/// At most [`BlockingPoolLimits::workers`] jobs run at once and at most
/// [`BlockingPoolLimits::queued`] more wait for a worker; beyond that a call
/// fails with [`ErrorKind::Busy`] instead of queueing.
///
/// Started work cannot be interrupted. A job keeps its worker slot until it
/// returns, even when its caller stops waiting, and [`Self::shutdown`] waits
/// for it. Clones share one pool.
#[derive(Clone)]
pub struct BlockingPool {
    inner: Arc<Inner>,
}

struct Inner {
    limits: BlockingPoolLimits,
    admission: Arc<Semaphore>,
    workers: Arc<Semaphore>,
    token: CancellationToken,
}

impl BlockingPool {
    /// Creates a pool with the given limits. Needs no runtime until used.
    pub fn new(limits: BlockingPoolLimits) -> Self {
        Self {
            inner: Arc::new(Inner {
                limits,
                admission: Arc::new(Semaphore::new(limits.admitted())),
                workers: Arc::new(Semaphore::new(limits.workers().get())),
                token: CancellationToken::new(),
            }),
        }
    }

    /// Returns the pool's limits.
    pub fn limits(&self) -> BlockingPoolLimits {
        self.inner.limits
    }

    /// Runs `work` on a blocking thread and returns its output.
    ///
    /// Waits for a worker without a deadline; see [`Self::run_by`].
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::Busy`] when every worker and queue slot is taken.
    /// - [`ErrorKind::ShuttingDown`] when the pool shuts down before `work`
    ///   starts.
    /// - [`ErrorKind::NoRuntime`] when called outside a Tokio runtime.
    /// - [`ErrorKind::TaskPanicked`] when `work` panics.
    /// - [`ErrorKind::TaskAborted`] when the runtime drops `work` unstarted.
    ///
    /// # Cancellation
    ///
    /// Dropping the future while queued releases the queue slot and `work`
    /// never runs. Dropping it after `work` started only stops the wait:
    /// `work` runs to completion, holding its slot, and `shutdown` waits for it.
    pub async fn run<T, F>(&self, task: &'static str, work: F) -> Result<T, Error>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        self.run_measured(None, task, work)
            .await
            .map(Measured::into_value)
    }

    /// Like [`Self::run`], but fails if `work` has not started by `deadline`.
    ///
    /// The deadline bounds only the queue wait, not the work itself.
    ///
    /// # Errors
    ///
    /// As [`Self::run`], plus [`ErrorKind::QueueTimeout`] when no worker
    /// became free before `deadline`; `work` then never runs.
    ///
    /// # Panics
    ///
    /// Panics if polled in a Tokio runtime without the time driver enabled.
    ///
    /// # Cancellation
    ///
    /// As [`Self::run`].
    pub async fn run_by<T, F>(
        &self,
        deadline: Instant,
        task: &'static str,
        work: F,
    ) -> Result<T, Error>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        self.run_measured(Some(deadline), task, work)
            .await
            .map(Measured::into_value)
    }

    /// Like [`Self::run_by`] with an optional queue deadline, and reports how
    /// long the call waited for a worker.
    ///
    /// Callers use the wait to tell pool contention from slow work: a
    /// [`ErrorKind::QueueTimeout`] or a long [`Measured::queue_wait`] is pool
    /// wait, never the tool's own run time.
    ///
    /// # Errors
    ///
    /// As [`Self::run_by`] (without the timeout when `deadline` is `None`).
    ///
    /// # Panics
    ///
    /// Panics if `deadline` is given and the call is polled in a Tokio runtime
    /// without the time driver enabled.
    ///
    /// # Cancellation
    ///
    /// As [`Self::run`].
    pub async fn run_measured<T, F>(
        &self,
        deadline: Option<Instant>,
        task: &'static str,
        work: F,
    ) -> Result<Measured<T>, Error>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        let queued_at = Instant::now();
        let permits = match deadline {
            None => self.admit().await?,
            Some(deadline) => {
                let deadline = ::tokio::time::Instant::from_std(deadline);
                ::tokio::time::timeout_at(deadline, self.admit())
                    .await
                    .map_err(|error| {
                        runtime_err!(QueueTimeout, "blocking work did not start in time", error)
                    })??
            }
        };
        let queue_wait: Duration = queued_at.elapsed();
        let value = self.execute(task, permits, work).await?;
        Ok(Measured::new(value, queue_wait))
    }

    /// Returns a snapshot of the pool's load.
    pub fn stats(&self) -> PoolStats {
        let inner = &self.inner;
        let workers = inner.limits.workers().get();
        let busy = workers.saturating_sub(inner.workers.available_permits());
        let admitted = inner
            .limits
            .admitted()
            .saturating_sub(inner.admission.available_permits());
        PoolStats::new(workers, busy, admitted.saturating_sub(busy))
    }

    /// Stops admitting work and waits until no job is running.
    ///
    /// Queued callers fail with [`ErrorKind::ShuttingDown`]; running jobs are
    /// awaited. The pool stays closed afterwards.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::ShutdownTimeout`] when jobs are still running at
    /// `deadline`; they keep running and a later `shutdown` waits again.
    ///
    /// # Panics
    ///
    /// Panics if polled outside a Tokio runtime with the time driver enabled.
    ///
    /// # Cancellation
    ///
    /// Dropping the future leaves the pool closed with no other effect.
    pub async fn shutdown(&self, deadline: Instant) -> Result<(), Error> {
        let inner = &self.inner;
        inner.token.cancel();
        inner.admission.close();
        let workers = inner.limits.workers().get();
        let all = inner.limits.workers_u32();
        let deadline = ::tokio::time::Instant::from_std(deadline);
        match ::tokio::time::timeout_at(deadline, inner.workers.acquire_many(all)).await {
            Ok(_permits) => Ok(()),
            Err(error) => {
                let running = workers.saturating_sub(inner.workers.available_permits());
                Err(runtime_err!(
                    ShutdownTimeout { running },
                    "blocking work is still running",
                    error,
                ))
            }
        }
    }

    async fn admit(&self) -> Result<(OwnedSemaphorePermit, OwnedSemaphorePermit), Error> {
        let inner = &self.inner;
        if inner.token.is_cancelled() {
            return Err(shutting_down());
        }
        let admission = Arc::clone(&inner.admission)
            .try_acquire_owned()
            .map_err(|error| match error {
                TryAcquireError::NoPermits => {
                    runtime_err!(Busy, "blocking pool is full", error)
                }
                TryAcquireError::Closed => shutting_down(),
            })?;
        let mut cancelled = pin!(inner.token.cancelled());
        let mut worker = pin!(Arc::clone(&inner.workers).acquire_owned());
        let worker = poll_fn(|context| {
            if let Poll::Ready(permit) = worker.as_mut().poll(context) {
                return Poll::Ready(permit.ok());
            }
            cancelled.as_mut().poll(context).map(|()| None)
        })
        .await;
        match worker {
            Some(worker) if !inner.token.is_cancelled() => Ok((admission, worker)),
            _ => Err(shutting_down()),
        }
    }

    async fn execute<T, F>(
        &self,
        task: &'static str,
        permits: (OwnedSemaphorePermit, OwnedSemaphorePermit),
        work: F,
    ) -> Result<T, Error>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        let handle = Handle::try_current()
            .map_err(|error| runtime_err!(NoRuntime, "no tokio runtime is running", error))?;
        // The permits move into the job so the slot is held until it returns.
        let job = handle.spawn_blocking(move || {
            let _permits = permits;
            work()
        });
        job.await.map_err(|error| {
            if error.is_panic() {
                runtime_err!(TaskPanicked { task }, "blocking work panicked", error)
            } else {
                runtime_err!(TaskAborted { task }, "blocking work was dropped", error)
            }
        })
    }
}

fn shutting_down() -> Error {
    runtime_err!(ShuttingDown, "blocking pool is shutting down")
}

impl fmt::Debug for BlockingPool {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = &self.inner;
        let workers = inner.limits.workers().get();
        formatter
            .debug_struct("BlockingPool")
            .field("limits", &inner.limits)
            .field(
                "busy_workers",
                &workers.saturating_sub(inner.workers.available_permits()),
            )
            .field("closed", &inner.token.is_cancelled())
            .finish()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<BlockingPool>();
    assert_send_sync::<BlockingPoolLimits>();
};
