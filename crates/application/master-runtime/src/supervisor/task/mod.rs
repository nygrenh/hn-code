//! One actor task: `open_epoch`, actor open, run, index pump and the final flush.
use crate::prelude::*;

use std::{
    convert::Infallible,
    future::Future,
    path::Path,
    sync::Arc,
    task::{Context, Poll, Waker},
};

use id_base::{ProjectId, SessionId};
use observe_base::tracing::warn;
use runtime_base::CancellationToken;
use session::SessionKey;
use session_runtime::{
    IndexWatch, MasterResources, ModelResolver, PhysicalOperations, ProjectWorkspace, SessionActor,
    SessionHandle, SessionPorts,
};
use tokio::sync::mpsc;

use folder::RepositoryPath;

use crate::{catalog_actor::CatalogHandle, data_dir::session_db, shared::Shared};

use super::ActorContext;

/// What a task reports to the supervisor.
#[derive(Debug)]
pub(super) enum Event {
    Opened {
        session_id: SessionId,
        generation: u64,
        handle: SessionHandle,
    },
    Exited {
        session_id: SessionId,
        generation: u64,
        exit: Exit,
    },
}

/// How an actor task ended.
#[derive(Debug)]
pub(super) enum Exit {
    /// Closed cleanly: idle close or shutdown.
    Closed,
    /// The open failed.
    OpenFailed(Error),
    /// The running actor failed.
    Failed(Error),
    /// The task panicked or was dropped.
    Lost,
}

/// Reports the exit even when the task unwinds.
struct ExitGuard {
    session_id: SessionId,
    generation: u64,
    events: mpsc::UnboundedSender<Event>,
    exit: Option<Exit>,
}

impl Drop for ExitGuard {
    fn drop(&mut self) {
        let exit = self.exit.take().unwrap_or(Exit::Lost);
        // A closed channel means the supervisor already stopped listening.
        let _gone = self.events.send(Event::Exited {
            session_id: self.session_id,
            generation: self.generation,
            exit,
        });
    }
}

/// The task body; failures are reported as events, never as the task's result.
pub(super) async fn actor_task(
    context: Arc<ActorContext>,
    session_id: SessionId,
    generation: u64,
    token: CancellationToken,
    events: mpsc::UnboundedSender<Event>,
    operations: PhysicalOperations,
) -> Result<(), Infallible> {
    let mut guard = ExitGuard {
        session_id,
        generation,
        events: events.clone(),
        exit: None,
    };
    guard.exit = Some(
        run(
            &context, session_id, generation, &token, &events, operations,
        )
        .await,
    );
    Ok(())
}

async fn run(
    context: &ActorContext,
    session_id: SessionId,
    generation: u64,
    token: &CancellationToken,
    events: &mpsc::UnboundedSender<Event>,
    operations: PhysicalOperations,
) -> Exit {
    let shared = &context.shared;
    let epoch = shared
        .call(
            shared
                .store()
                .set_session_open_epoch(session_id, Some(shared.epoch)),
            "open epoch not recorded",
        )
        .await;
    if let Err(error) = epoch {
        return Exit::OpenFailed(error);
    }
    let dir = shared.dir.session_dir(session_id);
    let blobs = match shared.ports.blobs.open(&dir) {
        Ok(blobs) => blobs,
        Err(error) => return Exit::OpenFailed(error),
    };
    let spools = match shared.ports.spools.open(&dir) {
        Ok(spools) => spools,
        Err(error) => return Exit::OpenFailed(error),
    };
    let (project, project_id, archived) = match project_workspace(shared, session_id, &dir).await {
        Ok(found) => found,
        Err(error) => return Exit::OpenFailed(error),
    };
    let ports = SessionPorts {
        store: Arc::clone(&shared.ports.session_store),
        resources: Arc::clone(&context.resources) as Arc<dyn MasterResources>,
        operations,
        models: Arc::clone(&context.models) as Arc<dyn ModelResolver>,
        blobs,
        tools: Arc::clone(&shared.ports.tools),
        tracker: Arc::clone(&shared.ports.tracker),
        executor: Arc::clone(&shared.ports.executor),
        spools,
        blocking: shared.ports.pool.clone(),
        project,
        environment: context.environments.commands(project_id),
    };
    let key = SessionKey {
        session_id,
        master_id: shared.master_id,
    };
    let opened = SessionActor::open(
        &session_db(&dir),
        key,
        ports,
        shared.config.parts().actor,
        token,
    )
    .await;
    let (actor, handle) = match opened {
        Ok(opened) => opened,
        Err(error) => return Exit::OpenFailed(Error::session(error, "session actor not opened")),
    };
    let index = handle.index_updates();
    if archived {
        close_gate(&handle);
    }
    let _gone = events.send(Event::Opened {
        session_id,
        generation,
        handle,
    });
    let (result, ()) = tokio::join!(Box::pin(actor.run()), pump(index.clone(), &context.catalog));
    context.catalog.apply(index.current()).await;
    match result {
        Ok(()) => {
            let closed = shared
                .call(
                    shared.store().set_session_open_epoch(session_id, None),
                    "open epoch not cleared",
                )
                .await;
            if let Err(error) = closed {
                warn!(session = %session_id, error = %error, "open epoch not cleared");
            }
            Exit::Closed
        }
        Err(error) => Exit::Failed(Error::session(error, "session actor failed")),
    }
}

/// Queues the archive gate on the control inbox before anyone can route work; the actor
/// applies control messages first (S3-2 O2). Not awaited: its loop has not started.
fn close_gate(handle: &SessionHandle) {
    let mut gate = std::pin::pin!(handle.archive());
    let mut context = Context::from_waker(Waker::noop());
    // The first poll sends the control message.
    if let Poll::Ready(Err(error)) = gate.as_mut().poll(&mut context) {
        warn!(error = %error, "archived session's work gate not closed");
    }
}

/// Resolves the session's project and its folder (S3-1 §2.12), and whether the session
/// is archived.
async fn project_workspace(
    shared: &Shared,
    session_id: SessionId,
    session_dir: &Path,
) -> Result<(ProjectWorkspace, ProjectId, bool), Error> {
    let entry = shared
        .call(
            shared.store().get_session(session_id),
            "session read failed",
        )
        .await?;
    let project_id = entry.parts().project_id;
    let archived = matches!(
        entry.parts().lifecycle,
        catalog::SessionLifecycle::Archived(_)
    );
    let project = shared
        .call(
            shared.store().get_project(project_id),
            "project read failed",
        )
        .await?;
    let folder = RepositoryPath::new(project.repo_path.as_str()).map_err(|source| {
        master_runtime_err!(
            Invalid { field: "project" },
            "project folder is invalid",
            source
        )
    })?;
    let workspace = ProjectWorkspace {
        folder,
        file_limits: shared.config.parts().file_limits,
        tracking_dir: session_dir.join("changes"),
        scratch_dir: session_dir.join("scratch"),
        data_dir: shared.dir.root().to_path_buf(),
    };
    Ok((workspace, project_id, archived))
}

/// Forwards coalesced index updates until the actor stops publishing.
async fn pump(mut index: IndexWatch, catalog: &CatalogHandle) {
    catalog.apply(index.current()).await;
    while let Ok(update) = index.changed().await {
        catalog.apply(update).await;
    }
}
