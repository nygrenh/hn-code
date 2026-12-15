//! The session's project folder: its RW lock, the tools' handle and change tracking.
//!
//! Lock order (S3-1 §2.4 rule 3): the folder lock before the executor's process slots.
//! `session-active` is per session, held while anything runs, so no cycle can form.
use crate::prelude::*;

use std::{sync::Arc, time::Duration};

use tokio::{
    sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock},
    time::timeout,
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
        let lock = Arc::clone(&self.lock);
        match mode {
            LockMode::Shared => timeout(self.wait, lock.read_owned())
                .await
                .map(|guard| FolderGuard::Shared { _guard: guard }),
            LockMode::Exclusive => timeout(self.wait, lock.write_owned())
                .await
                .map(|guard| FolderGuard::Exclusive { _guard: guard }),
        }
        .map_err(|_elapsed| busy())
    }
}

pub(crate) fn busy() -> Error {
    session_runtime_err!(WorkspaceBusy, "the project folder stayed busy")
}
