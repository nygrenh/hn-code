//! The `<db>.lock` sidecar: shared while a handle is open, exclusive while a rebuild runs.
use crate::prelude::*;

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;
use std::time::Duration;

use tokio::time::Instant;

/// How long an open waits for another process's rebuild or for its handle to close.
pub(crate) const LOCK_WAIT: Duration = Duration::from_secs(5);

const POLL: Duration = Duration::from_millis(20);

/// An advisory lock on the sidecar file; dropping it releases the lock.
///
/// The sidecar is never removed: removing it would let two processes lock
/// different files.
pub(crate) struct DbLock {
    file: File,
}

impl DbLock {
    /// Opens or creates the sidecar at `path` without locking it.
    pub(crate) fn open(path: &Path) -> Result<Self, Error> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(|error| {
                client_cache_err!(Io, "cannot open the client database lock", error)
            })?;
        Ok(Self { file })
    }

    /// Takes a shared lock, waiting until `deadline` while a rebuild holds it.
    pub(crate) async fn shared(&self, deadline: Instant) -> Result<(), Error> {
        loop {
            match self.file.try_lock_shared() {
                Ok(()) => return Ok(()),
                Err(TryLockError::WouldBlock) => wait(deadline).await?,
                Err(TryLockError::Error(error)) => return Err(lock_failed(error)),
            }
        }
    }

    /// Takes the exclusive lock when no other handle holds the sidecar.
    pub(crate) fn try_exclusive(&self) -> Result<bool, Error> {
        match self.file.try_lock() {
            Ok(()) => Ok(true),
            Err(TryLockError::WouldBlock) => Ok(false),
            Err(TryLockError::Error(error)) => Err(lock_failed(error)),
        }
    }

    pub(crate) fn unlock(&self) -> Result<(), Error> {
        self.file.unlock().map_err(lock_failed)
    }
}

/// Sleeps one poll interval, or fails with `Busy` once `deadline` passed.
pub(crate) async fn wait(deadline: Instant) -> Result<(), Error> {
    let now = Instant::now();
    if now >= deadline {
        return Err(client_cache_err!(
            Busy,
            "client database is held by another process"
        ));
    }
    tokio::time::sleep(POLL.min(deadline - now)).await;
    Ok(())
}

fn lock_failed(error: std::io::Error) -> Error {
    client_cache_err!(Io, "cannot lock the client database", error)
}
