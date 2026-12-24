//! The session supervisor (S3-1 §2.2): lazy actor open, restart with backoff,
//! availability marking, idle close and draining shutdown.
use crate::prelude::*;

use std::sync::Arc;

use id_base::SessionId;
use session_runtime::SessionHandle;
use tokio::sync::{mpsc, oneshot};

use crate::{
    catalog_actor::CatalogHandle, environments::Environments, models::Resolver,
    resources::Resources, shared::Shared,
};

pub(crate) use registry::Registry;

mod registry;
mod task;

/// Bound of the supervisor inbox; a full inbox answers `Busy`.
const INBOX: usize = 256;

/// What an actor task needs besides its session id.
#[derive(Debug)]
pub(crate) struct ActorContext {
    pub(crate) shared: Arc<Shared>,
    pub(crate) catalog: CatalogHandle,
    pub(crate) resources: Arc<Resources>,
    pub(crate) models: Arc<Resolver>,
    pub(crate) environments: Arc<Environments>,
}

/// Held while a caller uses an actor in a way that must keep it open, such as a
/// subscription; the supervisor does not close an actor with outstanding leases.
#[derive(Clone, Debug)]
pub(crate) struct ActivityLease(Arc<()>);

/// An open actor's handle and a lease on it.
#[derive(Clone, Debug)]
pub(crate) struct Activated {
    pub(crate) handle: SessionHandle,
    pub(crate) lease: ActivityLease,
}

type Reply<T> = oneshot::Sender<Result<T, Error>>;

/// Whether a closed actor may be opened again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CloseMode {
    /// Archive eviction: a later activation opens it again.
    Evict,
    /// Delete: activation is refused until [`Supervisor::forget`].
    Retire,
}

#[derive(Debug)]
enum Command {
    Activate(SessionId, Reply<Activated>),
    Reopen(SessionId, Reply<Activated>),
    OpenActors(oneshot::Sender<usize>),
    Close(SessionId, CloseMode, Reply<()>),
    Forget(SessionId),
    Peek(SessionId, oneshot::Sender<Option<SessionHandle>>),
    RefreshContexts,
}

/// Talks to the supervisor task. Cheap to clone.
#[derive(Clone, Debug)]
pub(crate) struct Supervisor {
    tx: mpsc::Sender<Command>,
}

impl Supervisor {
    pub(crate) fn new(context: ActorContext) -> (Self, Registry) {
        let (tx, rx) = mpsc::channel(INBOX);
        (Self { tx }, Registry::new(Arc::new(context), rx))
    }

    /// Returns the session's actor, opening it on first use.
    pub(crate) async fn activate(&self, session_id: SessionId) -> Result<Activated, Error> {
        self.ask(|reply| Command::Activate(session_id, reply)).await
    }

    /// Clears a session's failure history and unavailability, then activates it.
    pub(crate) async fn reopen(&self, session_id: SessionId) -> Result<Activated, Error> {
        self.ask(|reply| Command::Reopen(session_id, reply)).await
    }

    /// Closes the session's actor and waits until its task exited; the actor drains as
    /// on shutdown. Unbounded here: callers bound it with their own deadline.
    pub(crate) async fn close(&self, session_id: SessionId, mode: CloseMode) -> Result<(), Error> {
        let (reply, answer) = oneshot::channel();
        self.send(Command::Close(session_id, mode, reply))?;
        answer.await.map_err(|_gone| Error::shutting_down())?
    }

    /// Drops a retired session's slot after its delete finished.
    pub(crate) fn forget(&self, session_id: SessionId) -> Result<(), Error> {
        self.send(Command::Forget(session_id))
    }

    /// The handle of a running actor, without opening one.
    pub(crate) async fn peek(&self, session_id: SessionId) -> Result<Option<SessionHandle>, Error> {
        let (reply, answer) = oneshot::channel();
        self.send(Command::Peek(session_id, reply))?;
        answer.await.map_err(|_gone| Error::shutting_down())
    }

    /// Has every running actor measure its context usage again.
    pub(crate) fn refresh_contexts(&self) -> Result<(), Error> {
        self.send(Command::RefreshContexts)
    }

    /// Returns how many actors are open or opening.
    pub(crate) async fn open_actors(&self) -> Result<usize, Error> {
        let (reply, answer) = oneshot::channel();
        self.send(Command::OpenActors(reply))?;
        answer.await.map_err(|_gone| Error::shutting_down())
    }

    async fn ask<T>(&self, command: impl FnOnce(Reply<T>) -> Command) -> Result<T, Error> {
        let (reply, answer) = oneshot::channel();
        self.send(command(reply))?;
        answer.await.map_err(|_gone| Error::shutting_down())?
    }

    fn send(&self, command: Command) -> Result<(), Error> {
        self.tx.try_send(command).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => {
                master_runtime_err!(Busy, "session supervisor inbox is full")
            }
            mpsc::error::TrySendError::Closed(_) => Error::shutting_down(),
        })
    }
}

impl ActivityLease {
    fn new() -> Self {
        Self(Arc::new(()))
    }

    fn is_shared(this: &Self) -> bool {
        Arc::strong_count(&this.0) > 1
    }
}
