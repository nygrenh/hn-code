//! `GitWorkspace`: the port implementation.
use crate::prelude::*;

use crate::git::Git;
use base::BoxFuture;
use std::{ffi::OsString, fmt};
use worktree::{
    ApplyOutcome, ApplyRequest, CommitMessage, CommitOutcome, InspectRequest, Inspection,
    OperationControl, OutputSink, PrepareRequest, PreparedWorkspace, RemoveOutcome, RemoveRequest,
    RepositoryInfo, RepositoryPath, Revision, RevisionTarget, Workspace, WorktreePath,
};

mod inspect;
mod mutate;
mod prepare;
mod query;

/// Git-backed [`Workspace`]. Cheap to clone; holds no repository state.
#[derive(Clone)]
pub struct GitWorkspace {
    git: Git,
}

impl GitWorkspace {
    /// Uses the git executable `program` (a path, or a name looked up on `PATH`).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfiguration`] for an empty program. No
    /// process starts.
    pub fn new(program: impl Into<OsString>) -> Result<Self, Error> {
        let program = program.into();
        if program.is_empty() {
            return Err(worktree_git_err!(
                InvalidConfiguration,
                "git program is empty"
            ));
        }
        Ok(Self {
            git: Git::new(program),
        })
    }
}

impl Default for GitWorkspace {
    /// Uses `git` from `PATH`.
    fn default() -> Self {
        Self {
            git: Git::new(OsString::from("git")),
        }
    }
}

impl fmt::Debug for GitWorkspace {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GitWorkspace")
            .field("git", &self.git)
            .finish()
    }
}

impl Workspace for GitWorkspace {
    fn probe<'a>(
        &'a self,
        path: &'a RepositoryPath,
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<RepositoryInfo, worktree::Error>> {
        Box::pin(async move { self.probe_repository(path, control).await.map_err(to_port) })
    }

    fn prepare<'a>(
        &'a self,
        request: &'a PrepareRequest,
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<PreparedWorkspace, worktree::Error>> {
        Box::pin(async move {
            self.prepare_worktree(request, control)
                .await
                .map_err(to_port)
        })
    }

    fn inspect<'a>(
        &'a self,
        request: &'a InspectRequest,
        sink: &'a mut dyn OutputSink,
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<Inspection, worktree::Error>> {
        Box::pin(async move {
            self.inspect_worktree(request, sink, control)
                .await
                .map_err(to_port)
        })
    }

    fn commit<'a>(
        &'a self,
        worktree: &'a WorktreePath,
        message: &'a CommitMessage,
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<CommitOutcome, worktree::Error>> {
        Box::pin(async move {
            self.commit_worktree(worktree, message, control)
                .await
                .map_err(to_port)
        })
    }

    fn apply<'a>(
        &'a self,
        request: &'a ApplyRequest,
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<ApplyOutcome, worktree::Error>> {
        Box::pin(async move { self.apply_revision(request, control).await.map_err(to_port) })
    }

    fn revision<'a>(
        &'a self,
        target: &'a RevisionTarget,
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<Revision, worktree::Error>> {
        Box::pin(async move { self.resolve(target, control).await.map_err(to_port) })
    }

    fn remove<'a>(
        &'a self,
        request: &'a RemoveRequest,
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<RemoveOutcome, worktree::Error>> {
        Box::pin(async move {
            self.remove_worktree(request, control)
                .await
                .map_err(to_port)
        })
    }
}

/// Translates an adapter error to the port's kind, keeping it as the source.
fn to_port(error: Error) -> worktree::Error {
    let kind = match error.kind() {
        ErrorKind::Collision => worktree::ErrorKind::Collision,
        ErrorKind::Dirty => worktree::ErrorKind::Dirty,
        ErrorKind::NotFound => worktree::ErrorKind::NotFound,
        ErrorKind::NotARepository => worktree::ErrorKind::NotARepository,
        ErrorKind::NotFastForward => worktree::ErrorKind::NotFastForward,
        ErrorKind::Spawn | ErrorKind::Git | ErrorKind::OutputTooLarge => worktree::ErrorKind::Git,
        ErrorKind::Io | ErrorKind::Sink => worktree::ErrorKind::Io,
        ErrorKind::Timeout => worktree::ErrorKind::Timeout,
        ErrorKind::Cancelled => worktree::ErrorKind::Cancelled,
        ErrorKind::InvalidConfiguration | ErrorKind::Cleanup | ErrorKind::Internal => {
            worktree::ErrorKind::Internal
        }
    };
    let message = error.message().to_owned();
    error_base::translate(error, kind, message)
}

/// Wraps a port value error raised while reading git output.
fn invalid_output(error: worktree::Error) -> Error {
    worktree_git_err!(Git, "git returned an invalid value", error)
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<GitWorkspace>();
};
