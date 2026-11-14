//! Waits bounded by the call's deadline and cancellation, and blocking work on the pool.
use crate::prelude::*;

use agent::ToolContext;
use std::{future::Future, sync::Arc};
use worktree::WorkspaceHandle;

/// How a bounded wait ended.
pub(crate) enum Step<T> {
    Done(T),
    TimedOut,
    Cancelled,
}

/// Awaits `work` until the call's deadline or cancellation.
pub(crate) async fn bounded<T>(
    context: &ToolContext<'_>,
    work: impl Future<Output = T>,
) -> Step<T> {
    // Never start work once the deadline has passed.
    if std::time::Instant::now() >= context.deadline() {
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

/// Runs `work` against the workspace on the blocking pool, bounded as [`bounded`].
///
/// Work that already started keeps running after a timeout or cancellation;
/// its effects may land, which the caller reports as possibly effectful.
pub(crate) async fn blocking<T, F>(
    context: &ToolContext<'_>,
    task: &'static str,
    work: F,
) -> Step<Result<T, Error>>
where
    T: Send + 'static,
    F: FnOnce(&dyn WorkspaceHandle) -> Result<T, Error> + Send + 'static,
{
    let workspace = Arc::clone(context.workspace());
    let pool = context.blocking();
    bounded(context, async move {
        pool.run(task, move || work(workspace.as_ref()))
            .await
            .map_err(pool_error)
            .and_then(|result| result)
    })
    .await
}

fn pool_error(error: runtime_base::Error) -> Error {
    match error.kind() {
        runtime_base::ErrorKind::Busy => {
            tools_workspace_err!(Busy, "the workspace is busy; try again", error)
        }
        _ => tools_workspace_err!(Internal, "blocking workspace work failed", error),
    }
}
