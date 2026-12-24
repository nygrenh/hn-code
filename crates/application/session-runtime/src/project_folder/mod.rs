//! The session's project folder: its RW lock, the tools' handle and change tracking.
//!
//! Lock order (S3-1 §2.4 rule 3): the folder lock before the executor's process slots.
//! A folder is only waited for by its own session, so no cycle forms with `session-active`.
use crate::prelude::*;

use std::{
    fmt,
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Waker},
    time::Duration,
};

use tokio::{
    sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock},
    task::coop::unconstrained,
    time::{Instant, timeout_at},
};

pub(crate) use changes::ChangeRecorder;
pub(crate) use handle::{LazyHandle, SessionBlobSink};

mod changes;
mod handle;

/// A held folder lock; dropping it releases the lock.
#[derive(Debug)]
pub(crate) enum FolderGuard {
    /// Reads only.
    Shared { _guard: OwnedRwLockReadGuard<()> },
    /// Writes or runs processes.
    Exclusive { _guard: OwnedRwLockWriteGuard<()> },
}

/// The mode a tool or item needs the folder in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LockMode {
    Shared,
    Exclusive,
}

/// Orders this session's tools and commands; other sessions are not locked out.
#[derive(Clone, Debug)]
pub(crate) struct FolderLock {
    /// Writer-preferring and FIFO: tokio's `RwLock` queues readers behind a writer.
    lock: Arc<RwLock<()>>,
    wait: Duration,
}

impl FolderLock {
    pub(crate) fn new(wait: Duration) -> Self {
        Self {
            lock: Arc::new(RwLock::new(())),
            wait,
        }
    }

    /// Takes the folder in `mode`.
    ///
    /// # Errors
    ///
    /// `WorkspaceBusy` when the lock stayed taken past `resource_wait_max`.
    pub(crate) async fn acquire(&self, mode: LockMode) -> Result<FolderGuard, Error> {
        self.enqueue(mode).acquire().await
    }

    /// Joins the lock's FIFO queue now and returns the place in line.
    ///
    /// The waiter is registered synchronously, so a ticket taken before another
    /// is granted first when they conflict. The wait bound starts here. Dropping
    /// the ticket leaves the queue.
    pub(crate) fn enqueue(&self, mode: LockMode) -> FolderTicket {
        let lock = Arc::clone(&self.lock);
        // Unconstrained: a spent task budget would skip joining the queue.
        let mut wait: Pin<Box<dyn Future<Output = FolderGuard> + Send>> = match mode {
            LockMode::Shared => Box::pin(async move {
                FolderGuard::Shared {
                    _guard: unconstrained(lock.read_owned()).await,
                }
            }),
            LockMode::Exclusive => Box::pin(async move {
                FolderGuard::Exclusive {
                    _guard: unconstrained(lock.write_owned()).await,
                }
            }),
        };
        // One poll with a no-op waker enqueues the waiter; the later await re-registers.
        let polled = wait.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        let state = match polled {
            Poll::Ready(guard) => TicketState::Granted(guard),
            Poll::Pending => TicketState::Waiting(wait),
        };
        FolderTicket {
            state,
            deadline: Instant::now() + self.wait,
        }
    }
}

/// A place in the folder lock's queue, possibly already granted.
pub(crate) struct FolderTicket {
    state: TicketState,
    deadline: Instant,
}

enum TicketState {
    Granted(FolderGuard),
    Waiting(Pin<Box<dyn Future<Output = FolderGuard> + Send>>),
}

impl FolderTicket {
    /// Waits for the guard until the ticket's deadline.
    ///
    /// # Errors
    ///
    /// `WorkspaceBusy` when the lock stayed taken past `resource_wait_max`
    /// counted from [`FolderLock::enqueue`].
    pub(crate) async fn acquire(self) -> Result<FolderGuard, Error> {
        match self.state {
            TicketState::Granted(guard) => Ok(guard),
            TicketState::Waiting(wait) => timeout_at(self.deadline, wait)
                .await
                .map_err(|_elapsed| busy()),
        }
    }
}

impl fmt::Debug for FolderTicket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FolderTicket")
            .field("granted", &matches!(self.state, TicketState::Granted(_)))
            .finish_non_exhaustive()
    }
}

pub(crate) fn busy() -> Error {
    session_runtime_err!(WorkspaceBusy, "the project folder stayed busy")
}
