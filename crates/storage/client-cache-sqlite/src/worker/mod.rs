//! The cache thread: owns a current-thread runtime and the connection, runs jobs in order.
//!
//! Callers block on a reply channel, so no caller needs a Tokio runtime and no
//! runtime is ever entered or dropped on a caller's async worker.
use crate::prelude::*;

use std::future::Future;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError, mpsc};
use std::thread::JoinHandle;

use storage_base::SqliteDb;
use tokio::runtime::{Builder, Runtime};

use crate::lock::DbLock;
use crate::recovery::Opened;
use crate::store::{CacheLimits, OpenOutcome};

type Job = Box<dyn FnOnce(&Worker) + Send>;

/// What a job runs against.
pub(crate) struct Worker {
    runtime: Runtime,
    db: SqliteDb,
    limits: CacheLimits,
    /// Held shared until the connection is closed, so no rebuild replaces the file.
    lock: DbLock,
}

impl Worker {
    /// Drives `future` to completion on the cache thread.
    pub(crate) fn block_on<F: Future>(&self, future: F) -> F::Output {
        self.runtime.block_on(future)
    }

    pub(crate) fn db(&self) -> &SqliteDb {
        &self.db
    }

    pub(crate) fn limits(&self) -> CacheLimits {
        self.limits
    }
}

/// The handle to the cache thread. Dropping it stops and joins the thread.
pub(crate) struct CacheThread {
    jobs: Mutex<Option<mpsc::Sender<Job>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl CacheThread {
    /// Starts the thread and opens `path` on it; returns once the open finished.
    pub(crate) fn start(path: PathBuf, limits: CacheLimits) -> Result<(Self, OpenOutcome), Error> {
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (jobs_tx, jobs_rx) = mpsc::channel::<Job>();
        let thread = std::thread::Builder::new()
            .name(String::from("hn-code-client-cache"))
            .spawn(move || run(&path, limits, &ready_tx, &jobs_rx))
            .map_err(|error| client_cache_err!(Io, "cannot start the cache thread", error))?;
        let handle = Self {
            jobs: Mutex::new(Some(jobs_tx)),
            thread: Mutex::new(Some(thread)),
        };
        // On failure the thread has already returned; dropping the handle joins it.
        match ready_rx.recv() {
            Ok(Ok(outcome)) => Ok((handle, outcome)),
            Ok(Err(error)) => Err(error),
            Err(error) => Err(client_cache_err!(Closed, "the cache thread stopped", error)),
        }
    }

    /// Runs `work` on the cache thread and waits for its result.
    pub(crate) fn call<T, F>(&self, work: F) -> Result<T, Error>
    where
        T: Send + 'static,
        F: FnOnce(&Worker) -> Result<T, Error> + Send + 'static,
    {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let job: Job = Box::new(move |worker| {
            // The caller may have gone; the work is done either way.
            let _ignored = reply_tx.send(work(worker));
        });
        {
            let jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(sender) = jobs.as_ref() else {
                return Err(client_cache_err!(Closed, "the client cache is closed"));
            };
            if sender.send(job).is_err() {
                return Err(client_cache_err!(Closed, "the cache thread stopped"));
            }
        }
        reply_rx
            .recv()
            .map_err(|error| client_cache_err!(Closed, "the cache thread stopped", error))?
    }

    /// Stops accepting jobs, lets queued ones finish, closes the connection and
    /// joins the thread. Idempotent.
    pub(crate) fn stop(&self) -> Result<(), Error> {
        drop(
            self.jobs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
        );
        let thread = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        match thread.map(JoinHandle::join) {
            Some(Err(_panic)) => Err(client_cache_err!(Closed, "the cache thread panicked")),
            Some(Ok(())) | None => Ok(()),
        }
    }
}

impl Drop for CacheThread {
    fn drop(&mut self) {
        // A panic was already reported to the caller whose job it interrupted.
        let _ignored = self.stop();
    }
}

type Ready = mpsc::SyncSender<Result<OpenOutcome, Error>>;

fn run(path: &std::path::Path, limits: CacheLimits, ready: &Ready, jobs: &mpsc::Receiver<Job>) {
    let runtime = match Builder::new_current_thread().enable_time().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ignored = ready.send(Err(client_cache_err!(
                Io,
                "cannot build the cache runtime",
                error
            )));
            return;
        }
    };
    let Opened { db, outcome, lock } = match runtime.block_on(crate::recovery::open(path)) {
        Ok(opened) => opened,
        Err(error) => {
            let _ignored = ready.send(Err(error));
            return;
        }
    };
    let worker = Worker {
        runtime,
        db,
        limits,
        lock,
    };
    if ready.send(Ok(outcome)).is_ok() {
        while let Ok(job) = jobs.recv() {
            job(&worker);
        }
    }
    // Closing the last connection checkpoints the WAL; only then release the lock.
    worker.block_on(worker.db.close());
    drop(worker.lock);
}
