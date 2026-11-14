//! The session's worktree: its RW lock, lazy preparation and the tools' handle.
//!
//! Lock order (S3-1 §2.4 rule 3): `worktree` before `repo(project)`; processes are the
//! executor's own slots. `session-active` is per session, held while anything runs, so
//! nobody waits for it while holding this session's worktree except a workspace item
//! whose session holds nothing else; no cycle can form.
use crate::prelude::*;

use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use runtime_base::CancellationToken;
use tokio::{
    sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock, mpsc},
    time::timeout,
};
use worktree::Workspace;

use crate::{MasterResources, ProjectWorkspace, port::ChildMessage};

pub(crate) use handle::{LazyHandle, SessionBlobSink};
pub(crate) use prepare::PrepareStep;

mod handle;
mod prepare;

/// A held worktree lock; dropping it releases the lock.
#[derive(Debug)]
pub(crate) enum WorktreeGuard {
    /// Reads only.
    Shared { _guard: OwnedRwLockReadGuard<()> },
    /// Writes or runs processes.
    Exclusive { _guard: OwnedRwLockWriteGuard<()> },
}

/// The mode a tool or item needs the worktree in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LockMode {
    Shared,
    Exclusive,
}

/// What every worktree user shares: the port, the lock, the project and the actor.
#[derive(Clone)]
pub(crate) struct WorkspaceCtx {
    pub(crate) workspace: Arc<dyn Workspace>,
    pub(crate) resources: Arc<dyn MasterResources>,
    pub(crate) project: ProjectWorkspace,
    /// Writer-preferring and FIFO: tokio's `RwLock` queues readers behind a writer.
    pub(crate) lock: Arc<RwLock<()>>,
    pub(crate) requests: mpsc::Sender<ChildMessage>,
    /// Set by the actor once `WorkspacePrepared` is committed or restored.
    pub(crate) prepared: Arc<AtomicBool>,
    pub(crate) resource_wait: Duration,
    pub(crate) op_deadline: Duration,
}

impl fmt::Debug for WorkspaceCtx {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WorkspaceCtx")
            .field("project", &self.project.project_id)
            .field("resource_wait", &self.resource_wait)
            .finish_non_exhaustive()
    }
}

impl WorkspaceCtx {
    /// Takes the worktree in `mode`, preparing it first under the exclusive lock.
    ///
    /// `item` is the running item the prepare attempt belongs to.
    ///
    /// # Errors
    ///
    /// `WorkspaceBusy` when the lock or `repo(project)` stayed taken past
    /// `resource_wait_max`; the prepare errors otherwise. Nothing is held after an error.
    pub(crate) async fn acquire(
        &self,
        mode: LockMode,
        item: session::re_exports::ItemId,
        cancel: &CancellationToken,
    ) -> Result<WorktreeGuard, Error> {
        let lock = Arc::clone(&self.lock);
        if mode == LockMode::Shared && self.prepared.load(Ordering::Acquire) {
            let shared = timeout(self.resource_wait, lock.read_owned())
                .await
                .map_err(|_elapsed| busy())?;
            return Ok(WorktreeGuard::Shared { _guard: shared });
        }
        let exclusive = timeout(self.resource_wait, lock.write_owned())
            .await
            .map_err(|_elapsed| busy())?;
        self.prepare(item, cancel).await?;
        Ok(match mode {
            LockMode::Exclusive => WorktreeGuard::Exclusive { _guard: exclusive },
            LockMode::Shared => WorktreeGuard::Shared {
                _guard: exclusive.downgrade(),
            },
        })
    }
}

pub(crate) fn busy() -> Error {
    session_runtime_err!(WorkspaceBusy, "the workspace stayed busy")
}
