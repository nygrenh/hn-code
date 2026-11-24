//! Resumable session delete (S3-3 §8.3): catalog tx1 marks the row `deleting`, then the
//! actor is retired, the worktree and branch are removed under `repo(project)`, the
//! session directory moves to `trash/`, and catalog tx2 removes the row. Each step is
//! idempotent, so a crash after any of them resumes at startup.
use crate::prelude::*;

use std::{
    collections::HashSet,
    sync::{Mutex, PoisonError},
    time::Duration,
};

use catalog::{
    Actor, DeleteSessionBegin, DeleteSessionFinish, IdempotencyOutcome, IdempotencyRef,
    SessionActivity, SessionLifecycle,
};
use id_base::{IdempotencyKey, SessionId};
use observe_base::tracing::{info, warn};
use runtime_base::CancellationToken;
use tokio::time::timeout;
use worktree::{BranchName, OperationControl, RemoveRequest, RepositoryPath, WorktreePath};

use crate::{
    CommandOutcome,
    catalog_actor::CatalogHandle,
    data_dir::rename_synced,
    digest::{CommandIdentity, reference},
    resources::Resources,
    shared::Shared,
    startup::now,
    supervisor::{CloseMode, Supervisor},
};

const KIND: &str = "delete_session";

/// Where a test stops a delete, as a crash would.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DeleteFault {
    Begun,
    Retired,
    WorkspaceRemoved,
    Trashed,
}

/// Sessions whose delete runs now; a second run of the same session answers `Busy`.
#[derive(Debug, Default)]
pub(crate) struct Deletions(Mutex<HashSet<SessionId>>);

/// Releases a session's in-flight mark.
struct InFlight<'a> {
    deletions: &'a Deletions,
    session_id: SessionId,
}

impl Deletions {
    fn claim(&self, session_id: SessionId) -> Result<InFlight<'_>, Error> {
        let mut running = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !running.insert(session_id) {
            return Err(master_runtime_err!(Busy, "the session is being deleted"));
        }
        Ok(InFlight {
            deletions: self,
            session_id,
        })
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.deletions
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.session_id);
    }
}

/// What the delete steps use.
pub(crate) struct DeleteContext<'a> {
    pub(crate) shared: &'a Shared,
    pub(crate) resources: &'a Resources,
    /// `None` during startup reconcile, when no actor is open.
    pub(crate) supervisor: Option<&'a Supervisor>,
    /// `None` during startup reconcile, before the catalog actor runs.
    pub(crate) catalog: Option<&'a CatalogHandle>,
    pub(crate) deletions: &'a Deletions,
    #[cfg(test)]
    pub(crate) fault: Option<DeleteFault>,
}

/// Runs a delete, resumes a pending one with the same key, or replays a finished one.
pub(crate) async fn delete_session(
    context: &DeleteContext<'_>,
    session_id: SessionId,
    by: Actor,
    key: IdempotencyKey,
) -> Result<CommandOutcome<SessionId>, Error> {
    let shared = context.shared;
    let identity = CommandIdentity::new(KIND)?.field(session_id.as_bytes());
    let reference = reference(by, shared.master_id, key);
    let mut resume = false;
    if let Some(record) = shared
        .call(
            shared.store().idempotency_lookup(reference),
            "idempotency read failed",
        )
        .await?
    {
        let (kind, digest) = identity.peek();
        match record.replay(&kind, &digest) {
            Ok(_) => {
                return Ok(CommandOutcome {
                    value: session_id,
                    replayed: true,
                });
            }
            // Pending: the first run stopped part-way; its steps are idempotent.
            Err(error) if error.kind() == catalog::ErrorKind::Busy => resume = true,
            Err(error) => return Err(Error::catalog(error, "delete replay refused")),
        }
    }
    let _in_flight = context.deletions.claim(session_id)?;
    if !resume {
        begin(context, session_id, by, identity, reference).await?;
        #[cfg(test)]
        if context.fault == Some(DeleteFault::Begun) {
            return Err(crash());
        }
    }
    finish(context, session_id).await?;
    Ok(CommandOutcome {
        value: session_id,
        replayed: resume,
    })
}

/// Resumes a `deleting` row found at startup.
pub(crate) async fn resume(
    context: &DeleteContext<'_>,
    session_id: SessionId,
) -> Result<(), Error> {
    let _in_flight = context.deletions.claim(session_id)?;
    finish(context, session_id).await
}

/// Checks the open actor, then commits catalog tx1.
async fn begin(
    context: &DeleteContext<'_>,
    session_id: SessionId,
    by: Actor,
    identity: CommandIdentity,
    reference: IdempotencyRef,
) -> Result<(), Error> {
    let shared = context.shared;
    if let Some(supervisor) = context.supervisor
        && let Some(handle) = supervisor.peek(session_id).await?
    {
        // The live status is fresher than the index; tx1 checks the index again.
        let status = handle.status().current().status;
        SessionActivity {
            queued_items: 0,
            running_or_stopping: status == session::SessionStatus::Running,
            pending_approval: status == session::SessionStatus::AwaitingApproval,
        }
        .ensure_deletable()
        .map_err(|source| Error::catalog(source, "session is busy"))?;
    }
    let at = now()?;
    shared
        .call(
            shared.store().delete_session_begin(DeleteSessionBegin {
                session_id,
                by,
                at,
                claim: identity.claim(reference, at),
            }),
            "delete not begun",
        )
        .await?;
    shared.feeds.bump();
    Ok(())
}

/// Runs every step after tx1; each one is skipped or repeated harmlessly on resume.
async fn finish(context: &DeleteContext<'_>, session_id: SessionId) -> Result<(), Error> {
    let shared = context.shared;
    let entry = match shared.store().get_session(session_id).await {
        Ok(entry) => entry,
        Err(error) if matches!(error.kind(), catalog::ErrorKind::NotFound { .. }) => return Ok(()),
        Err(error) => return Err(Error::catalog(error, "session read failed")),
    };
    let SessionLifecycle::Deleting(request) = entry.parts().lifecycle else {
        return Err(Error::session_gone());
    };
    if let Some(supervisor) = context.supervisor {
        let parts = shared.config.parts();
        let bound = parts.actor_shutdown_deadline + parts.store_op_deadline;
        timeout(bound, supervisor.close(session_id, CloseMode::Retire))
            .await
            .map_err(|_elapsed| master_runtime_err!(Timeout, "session actor did not stop"))??;
    }
    #[cfg(test)]
    if context.fault == Some(DeleteFault::Retired) {
        return Err(crash());
    }
    remove_workspace(context, session_id, entry.parts().project_id).await?;
    #[cfg(test)]
    if context.fault == Some(DeleteFault::WorkspaceRemoved) {
        return Err(crash());
    }
    trash(shared, session_id).await?;
    #[cfg(test)]
    if context.fault == Some(DeleteFault::Trashed) {
        return Err(crash());
    }
    shared
        .call(
            shared.store().delete_session_finish(DeleteSessionFinish {
                session_id,
                removed_by: request.by,
                removed_at: now()?,
                outcome: deleted_outcome(session_id)?,
            }),
            "delete not finished",
        )
        .await?;
    shared.feeds.bump();
    if let Some(catalog) = context.catalog {
        catalog.forget(session_id).await;
    }
    if let Some(supervisor) = context.supervisor
        && let Err(error) = supervisor.forget(session_id)
    {
        warn!(session = %session_id, error = %error, "retired slot not released");
    }
    info!(session = %session_id, "session deleted");
    Ok(())
}

/// `git worktree remove` and the branch delete under `repo(project)`; both may be gone.
async fn remove_workspace(
    context: &DeleteContext<'_>,
    session_id: SessionId,
    project_id: id_base::ProjectId,
) -> Result<(), Error> {
    let shared = context.shared;
    let project = shared
        .call(
            shared.store().get_project(project_id),
            "project read failed",
        )
        .await?;
    let invalid = |source: worktree::Error| {
        master_runtime_err!(
            Invalid { field: "project" },
            "project worktree is invalid",
            source
        )
    };
    let request = RemoveRequest::new(
        RepositoryPath::new(project.repo_path.as_str()).map_err(invalid)?,
        WorktreePath::in_session_dir(&shared.dir.session_dir(session_id)).map_err(invalid)?,
        BranchName::for_session(project.slug.as_str(), session_id).map_err(invalid)?,
    );
    let limit: Duration = shared.config.parts().workspace_remove_deadline;
    let _repo = timeout(limit, context.resources.repo(project_id))
        .await
        .map_err(|_elapsed| master_runtime_err!(Timeout, "repository lock not granted"))??;
    let control =
        OperationControl::with_timeout(limit, CancellationToken::new()).map_err(|source| {
            master_runtime_err!(Workspace, "workspace deadline is invalid", source)
        })?;
    match shared.ports.workspace.remove(&request, &control).await {
        Ok(_) => Ok(()),
        // A repository that is gone holds no worktree or branch of ours.
        Err(error) if error.kind() == worktree::ErrorKind::NotARepository => {
            warn!(session = %session_id, error = %error, "repository missing; worktree not removed");
            Ok(())
        }
        Err(error) => Err(master_runtime_err!(
            Workspace,
            "session worktree not removed",
            error
        )),
    }
}

/// Moves `sessions/<id>` to `trash/<id>.<ms>`; a missing directory was moved already.
async fn trash(shared: &Shared, session_id: SessionId) -> Result<(), Error> {
    let from = shared.dir.session_dir(session_id);
    let to = shared
        .dir
        .trash_dir()
        .join(format!("{session_id}.{}", now()?.unix_millis()));
    shared
        .blocking("trash-session-dir", move || {
            if std::fs::symlink_metadata(&from).is_err() {
                return Ok(());
            }
            rename_synced(&from, &to)
        })
        .await
}

/// The idempotency outcome of a delete: the session id.
fn deleted_outcome(session_id: SessionId) -> Result<IdempotencyOutcome, Error> {
    IdempotencyOutcome::try_from(session_id.as_bytes().to_vec())
        .map_err(|source| Error::catalog(source, "invalid delete outcome"))
}

#[cfg(test)]
fn crash() -> Error {
    master_runtime_err!(Internal, "simulated crash")
}
