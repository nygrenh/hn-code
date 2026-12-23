//! Waits bounded by the call's deadline and cancellation, and supervised blocking work.
use crate::prelude::*;

use agent::{Entry, OperationEnd, OperationGuard, OperationKind, ToolContext, ToolPorts};
use folder::WorkspaceHandle;
use runtime_base::CancellationToken;
use std::{
    future::Future,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// How long checking a call's arguments waits for a blocking worker.
const CHECK_WAIT: Duration = Duration::from_secs(10);

/// How a bounded wait ended.
pub(crate) enum Step<T> {
    Done(T),
    TimedOut,
    Cancelled,
}

/// Lets blocking work end early on Stop or the deadline.
#[derive(Clone)]
pub(crate) struct Stop {
    cancellation: CancellationToken,
    deadline: Instant,
}

impl Stop {
    pub(crate) fn of(context: &ToolContext<'_>) -> Self {
        Self {
            cancellation: context.cancellation().clone(),
            deadline: context.deadline(),
        }
    }

    /// A stop whose deadline has passed.
    #[cfg(test)]
    pub(crate) fn expired() -> Self {
        Self {
            cancellation: CancellationToken::new(),
            deadline: Instant::now(),
        }
    }

    pub(crate) fn reached(&self) -> bool {
        self.cancellation.is_cancelled() || Instant::now() >= self.deadline
    }
}

/// What the worker did; the guard slot is taken by whoever starts or abandons the job.
enum Job<T> {
    Ran(Result<T, Error>),
    NotStarted(Entry),
    Abandoned,
}

type Slot = Arc<Mutex<Option<OperationGuard>>>;

/// Awaits `work` until the call's deadline or cancellation.
pub(crate) async fn bounded<T>(
    context: &ToolContext<'_>,
    work: impl Future<Output = T>,
) -> Step<T> {
    // Never start work once the deadline has passed.
    if Instant::now() >= context.deadline() {
        return Step::TimedOut;
    }
    let deadline = tokio::time::Instant::from_std(context.deadline());
    tokio::select! {
        biased;
        () = context.cancellation().cancelled() => Step::Cancelled,
        () = tokio::time::sleep_until(deadline) => Step::TimedOut,
        value = work => Step::Done(value),
    }
}

/// Runs `work` against the workspace on the blocking pool under the call's operation guard.
///
/// The guard moves into the job, which checks cancellation and deadline on entry
/// and finishes it when the work returns, so a dropped future leaves the job
/// supervised. Work that already started keeps running after a timeout or
/// cancellation; its effects may land, which the caller reports as possibly
/// effectful. A deadline reached while queued is [`ErrorKind::ResourceBusy`],
/// never a timeout of started work.
pub(crate) async fn blocking<T, F>(
    context: &ToolContext<'_>,
    task: &'static str,
    work: F,
) -> Step<Result<T, Error>>
where
    T: Send + 'static,
    F: FnOnce(&dyn WorkspaceHandle) -> Result<T, Error> + Send + 'static,
{
    if Instant::now() >= context.deadline() {
        return Step::TimedOut;
    }
    let guard = match context.begin_operation(OperationKind::Blocking, task) {
        Ok(guard) => guard,
        Err(error) if matches!(error.kind(), agent::ErrorKind::Cancelled) => {
            return Step::Cancelled;
        }
        Err(error) => {
            return Step::Done(Err(tools_workspace_err!(
                Internal,
                "operation could not be registered",
                error
            )));
        }
    };
    let slot: Slot = Arc::new(Mutex::new(Some(guard)));
    let job_slot = Arc::clone(&slot);
    let workspace = Arc::clone(context.workspace());
    let deadline = context.deadline();
    let job = move || {
        let Some(guard) = take(&job_slot) else {
            return Job::Abandoned;
        };
        match guard.enter() {
            Entry::Proceed => {
                let result = work(workspace.as_ref());
                let end = if result.is_ok() {
                    OperationEnd::Completed
                } else {
                    OperationEnd::Failed
                };
                guard.finish(end);
                Job::Ran(result)
            }
            entry => {
                guard.finish(OperationEnd::Completed);
                Job::NotStarted(entry)
            }
        }
    };
    let run = context.blocking().run_measured(Some(deadline), task, job);
    tokio::pin!(run);
    let expiry = tokio::time::Instant::from_std(deadline);
    let step = tokio::select! {
        biased;
        () = context.cancellation().cancelled() => {
            abandon(&slot);
            return Step::Cancelled;
        }
        () = tokio::time::sleep_until(expiry) => {
            // A job that already took the guard has started: that is a timeout.
            return if abandon(&slot) { Step::Done(Err(queue_timeout())) } else { Step::TimedOut };
        }
        step = &mut run => step,
    };
    match step {
        Ok(measured) => match measured.into_value() {
            Job::Ran(result) => Step::Done(result),
            Job::NotStarted(Entry::Cancelled) => Step::Cancelled,
            Job::NotStarted(_) => Step::Done(Err(queue_timeout())),
            Job::Abandoned => Step::Cancelled,
        },
        Err(error) => {
            abandon(&slot);
            Step::Done(Err(pool_error(error)))
        }
    }
}

/// Checks the arguments of a call that has not started; `work` only reads.
///
/// A dropped future leaves started work to the pool, which waits for it at shutdown.
pub(crate) async fn check<T, F>(
    ports: &ToolPorts<'_>,
    task: &'static str,
    work: F,
) -> Result<T, Error>
where
    T: Send + 'static,
    F: FnOnce(&dyn WorkspaceHandle) -> Result<T, Error> + Send + 'static,
{
    let workspace = Arc::clone(&ports.workspace);
    let job = move || work(workspace.as_ref());
    let run = ports
        .blocking
        .run_by(Instant::now() + CHECK_WAIT, task, job);
    run.await.map_err(pool_error)?
}

fn take(slot: &Slot) -> Option<OperationGuard> {
    slot.lock().unwrap_or_else(PoisonError::into_inner).take()
}

/// Ends the operation of a job that never started; false when the job already took it.
fn abandon(slot: &Slot) -> bool {
    take(slot)
        .map(|guard| guard.finish(OperationEnd::Completed))
        .is_some()
}

const QUEUE_TIMEOUT: &str = "no blocking worker became free before the deadline; try again";

fn queue_timeout() -> Error {
    tools_workspace_err!(ResourceBusy, QUEUE_TIMEOUT)
}

fn pool_error(error: runtime_base::Error) -> Error {
    match error.kind() {
        runtime_base::ErrorKind::Busy => {
            tools_workspace_err!(Busy, "the workspace is busy; try again", error)
        }
        runtime_base::ErrorKind::QueueTimeout => {
            tools_workspace_err!(ResourceBusy, QUEUE_TIMEOUT, error)
        }
        _ => tools_workspace_err!(Internal, "blocking workspace work failed", error),
    }
}
