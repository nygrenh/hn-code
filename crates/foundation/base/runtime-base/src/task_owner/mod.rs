//! Bounded ownership of async tasks.
use crate::prelude::*;

use std::{
    collections::{HashMap, VecDeque},
    fmt,
    future::Future,
    num::NonZeroUsize,
    time::Instant,
};

use ::tokio::{
    runtime::Handle,
    task::{Id, JoinError, JoinSet},
};
use base::BoxError;

pub use report::ShutdownReport;

mod report;

type TaskResult = Result<(), BoxError>;

/// Owns a bounded set of spawned async tasks and their cancellation.
///
/// Every task receives a child of the owner's [`CancellationToken`]. The
/// owner keeps every join handle: a task's failure or panic is reported by
/// [`Self::join_next`] or [`Self::shutdown`], never dropped.
///
/// A task that has finished counts against the capacity until it is reaped:
/// successes are reaped by [`Self::spawn`], failures only when reported.
///
/// Dropping the owner cancels its token and aborts every remaining task. Drop
/// cannot wait, so aborted tasks unwind at their next yield point on the
/// runtime; call [`Self::shutdown`] to observe their completion.
///
/// Tasks must not block their executor thread; blocking work belongs on
/// [`BlockingPool`]. An aborted task that blocks cannot finish its abort.
pub struct TaskOwner {
    name: &'static str,
    capacity: NonZeroUsize,
    token: CancellationToken,
    tasks: JoinSet<TaskResult>,
    names: HashMap<Id, &'static str>,
    failures: VecDeque<Error>,
    report: ShutdownReport,
}

impl TaskOwner {
    /// Creates an owner with its own root cancellation token.
    ///
    /// `name` labels the owner in `Debug` output.
    pub fn new(name: &'static str, capacity: NonZeroUsize) -> Self {
        Self::with_token(name, capacity, CancellationToken::new())
    }

    /// Creates an owner whose token is a child of `parent`.
    ///
    /// Cancelling `parent` cancels this owner and all its tasks.
    pub fn with_parent(
        name: &'static str,
        capacity: NonZeroUsize,
        parent: &CancellationToken,
    ) -> Self {
        Self::with_token(name, capacity, parent.child())
    }

    fn with_token(name: &'static str, capacity: NonZeroUsize, token: CancellationToken) -> Self {
        Self {
            name,
            capacity,
            token,
            tasks: JoinSet::new(),
            names: HashMap::new(),
            failures: VecDeque::new(),
            report: ShutdownReport::default(),
        }
    }

    /// Returns the owner's cancellation token.
    pub fn token(&self) -> &CancellationToken {
        &self.token
    }

    /// Returns the maximum number of owned tasks.
    pub fn capacity(&self) -> NonZeroUsize {
        self.capacity
    }

    /// Returns the number of owned tasks, including unreported failures.
    pub fn len(&self) -> usize {
        self.tasks.len() + self.failures.len()
    }

    /// Returns whether the owner holds no task and no unreported failure.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Cancels the owner's token, signalling every task. Does not wait.
    ///
    /// Afterwards [`Self::spawn`] fails with [`ErrorKind::ShuttingDown`].
    pub fn cancel(&self) {
        self.token.cancel();
    }

    /// Spawns a task on the current Tokio runtime.
    ///
    /// `start` receives a child token of the owner and returns the task
    /// future. An `Err` output is reported as [`ErrorKind::TaskFailed`].
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::ShuttingDown`] when the owner's token is cancelled.
    /// - [`ErrorKind::NoRuntime`] when called outside a Tokio runtime.
    /// - [`ErrorKind::Busy`] when the owner is at capacity after reaping
    ///   finished successful tasks.
    ///
    /// On error `start` is not called and nothing is spawned.
    pub fn spawn<F, Fut, E>(&mut self, task: &'static str, start: F) -> Result<(), Error>
    where
        F: FnOnce(CancellationToken) -> Fut,
        Fut: Future<Output = Result<(), E>> + Send + 'static,
        E: Into<BoxError>,
    {
        if self.token.is_cancelled() {
            return Err(runtime_err!(ShuttingDown, "task owner is shutting down"));
        }
        let handle = Handle::try_current()
            .map_err(|error| runtime_err!(NoRuntime, "no tokio runtime is running", error))?;
        self.reap_finished();
        if self.len() >= self.capacity.get() {
            return Err(runtime_err!(Busy, "task owner is at capacity"));
        }
        let future = start(self.token.child());
        let abort = self
            .tasks
            .spawn_on(async move { future.await.map_err(Into::into) }, &handle);
        self.names.insert(abort.id(), task);
        Ok(())
    }

    /// Waits for the next task to finish and returns its name or failure.
    ///
    /// Unreported failures are returned first. Returns `None` immediately
    /// when the owner holds no task.
    ///
    /// # Errors
    ///
    /// The inner result is [`ErrorKind::TaskFailed`] (source: the task's
    /// error), [`ErrorKind::TaskPanicked`] or [`ErrorKind::TaskAborted`].
    ///
    /// # Cancellation
    ///
    /// Cancel-safe: dropping the future loses no outcome. There is no
    /// deadline; select against the caller's own.
    pub async fn join_next(&mut self) -> Option<Result<&'static str, Error>> {
        if let Some(failure) = self.failures.pop_front() {
            return Some(Err(failure));
        }
        let result = self.tasks.join_next_with_id().await?;
        Some(self.outcome(result))
    }

    /// Cancels, drains until `deadline`, then aborts and joins stragglers.
    ///
    /// Tasks that finish before `deadline` are reported as completed or
    /// failed; tasks still running are aborted and awaited, so on return the
    /// owner holds no task. The abort phase is not bounded by `deadline`: it
    /// waits for each aborted task to reach a yield point.
    ///
    /// Failures and aborted task names are returned in the report, not as an
    /// error; [`ShutdownReport::into_result`] converts an unclean report.
    ///
    /// # Panics
    ///
    /// Panics if polled outside a Tokio runtime with the time driver enabled.
    ///
    /// # Cancellation
    ///
    /// If this future is dropped, the owner stays cancelled and keeps every
    /// unjoined task and every outcome collected so far; calling `shutdown`
    /// again resumes, and dropping the owner aborts the rest.
    pub async fn shutdown(&mut self, deadline: Instant) -> ShutdownReport {
        self.token.cancel();
        self.report.failures.extend(self.failures.drain(..));
        let deadline = ::tokio::time::Instant::from_std(deadline);
        while let Ok(Some(result)) =
            ::tokio::time::timeout_at(deadline, self.tasks.join_next_with_id()).await
        {
            self.collect(result);
        }
        if !self.tasks.is_empty() {
            self.tasks.abort_all();
            while let Some(result) = self.tasks.join_next_with_id().await {
                self.collect(result);
            }
        }
        std::mem::take(&mut self.report)
    }

    fn collect(&mut self, result: Result<(Id, TaskResult), JoinError>) {
        match self.outcome(result) {
            Ok(_task) => self.report.completed += 1,
            Err(error) => match error.kind() {
                ErrorKind::TaskAborted { task } => self.report.aborted.push(task),
                _ => self.report.failures.push(error),
            },
        }
    }

    fn reap_finished(&mut self) {
        while let Some(result) = self.tasks.try_join_next_with_id() {
            if let Err(error) = self.outcome(result) {
                self.failures.push_back(error);
            }
        }
    }

    fn outcome(
        &mut self,
        result: Result<(Id, TaskResult), JoinError>,
    ) -> Result<&'static str, Error> {
        match result {
            Ok((id, Ok(()))) => Ok(self.take_name(id)),
            Ok((id, Err(error))) => {
                let task = self.take_name(id);
                Err(runtime_err!(TaskFailed { task }, "task failed", error))
            }
            Err(error) => {
                let task = self.take_name(error.id());
                if error.is_panic() {
                    Err(runtime_err!(TaskPanicked { task }, "task panicked", error))
                } else {
                    Err(runtime_err!(
                        TaskAborted { task },
                        "task was aborted",
                        error
                    ))
                }
            }
        }
    }

    fn take_name(&mut self, id: Id) -> &'static str {
        self.names.remove(&id).unwrap_or("unnamed")
    }
}

impl Drop for TaskOwner {
    fn drop(&mut self) {
        // The JoinSet's own drop aborts the tasks.
        self.token.cancel();
    }
}

impl fmt::Debug for TaskOwner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TaskOwner")
            .field("name", &self.name)
            .field("capacity", &self.capacity)
            .field("running", &self.tasks.len())
            .field("unreported_failures", &self.failures.len())
            .field("cancelled", &self.token.is_cancelled())
            .finish()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<TaskOwner>();
    assert_send_sync::<ShutdownReport>();
};
