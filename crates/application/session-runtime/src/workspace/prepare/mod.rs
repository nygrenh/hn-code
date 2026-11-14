//! The `WorkspacePrepared` step (S3-1 §2.12): run by a child under the exclusive
//! worktree lock and `repo(project)`, committed through the actor.
use crate::prelude::*;

use std::sync::atomic::Ordering;

use runtime_base::CancellationToken;
use session::re_exports::{AttemptId, GitRev, ItemId};
use tokio::{sync::oneshot, time::timeout};
use work_queue::ResourceRequest;
use worktree::{OperationControl, PrepareRequest, PreparedWorkspace, RevisionTarget};

use super::{WorkspaceCtx, busy};
use crate::port::ChildMessage;

/// One step the actor commits for a preparing child.
#[derive(Debug)]
pub(crate) enum PrepareStep {
    /// Starts the `workspace_prepare` attempt; answers `false` when already prepared.
    Begin { item: ItemId, attempt: AttemptId },
    /// Commits `WorkspacePrepared`, finishing the attempt.
    Done {
        attempt: AttemptId,
        branch: String,
        base: GitRev,
    },
    /// Finishes the attempt of a prepare that failed.
    Failed { attempt: AttemptId },
}

impl WorkspaceCtx {
    /// Prepares the worktree once; the caller holds the exclusive lock.
    ///
    /// Idempotent across restarts: the port reattaches an existing worktree, and a
    /// committed `WorkspacePrepared` skips the step.
    ///
    /// # Errors
    ///
    /// `WorkspaceBusy` when `repo(project)` stayed taken, `Workspace` for a git
    /// failure, and `Unavailable` when the actor is gone. The attempt is finished then.
    pub(crate) async fn prepare(
        &self,
        item: ItemId,
        cancel: &CancellationToken,
    ) -> Result<(), Error> {
        if self.prepared.load(Ordering::Acquire) {
            return Ok(());
        }
        let attempt = AttemptId::random()
            .map_err(|source| session_runtime_err!(Entropy, "no attempt id", source))?;
        if !self.ask(PrepareStep::Begin { item, attempt }).await? {
            return Ok(());
        }
        match self.run_prepare(cancel).await {
            Ok(prepared) => {
                let base = GitRev::new(prepared.base().as_str()).map_err(|source| {
                    session_runtime_err!(Workspace, "prepared revision is invalid", source)
                })?;
                let step = PrepareStep::Done {
                    attempt,
                    branch: prepared.branch().as_str().to_owned(),
                    base,
                };
                self.ask(step).await.map(drop)
            }
            Err(error) => {
                // The failure is the error to report; a lost finish is closed by recovery.
                let _finished = self.ask(PrepareStep::Failed { attempt }).await;
                Err(error)
            }
        }
    }

    async fn run_prepare(&self, cancel: &CancellationToken) -> Result<PreparedWorkspace, Error> {
        let request = ResourceRequest::repo(self.project.project_id);
        let _repo = timeout(self.resource_wait, self.resources.acquire(request))
            .await
            .map_err(|_elapsed| busy())??;
        let control = OperationControl::with_timeout(self.op_deadline, cancel.child())
            .map_err(workspace_error)?;
        let target = RevisionTarget::Branch {
            repository: self.project.repository.clone(),
            branch: self.project.default_branch.clone(),
        };
        let base = self
            .workspace
            .revision(&target, &control)
            .await
            .map_err(workspace_error)?;
        let request = PrepareRequest::new(
            self.project.repository.clone(),
            self.project.worktree.clone(),
            self.project.branch.clone(),
            base,
        )
        .map_err(workspace_error)?;
        self.workspace
            .prepare(&request, &control)
            .await
            .map_err(workspace_error)
    }

    async fn ask(&self, step: PrepareStep) -> Result<bool, Error> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(ChildMessage::Prepare(step, reply))
            .await
            .map_err(|_closed| Error::unavailable())?;
        answer.await.map_err(|_dropped| Error::unavailable())?
    }
}

pub(crate) fn workspace_error(source: worktree::Error) -> Error {
    session_runtime_err!(Workspace, "workspace operation failed", source)
}
