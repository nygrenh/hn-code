//! The public handle: construction, limits, close.
use crate::prelude::*;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use storage_base::PragmaReport;

use crate::error::from_open;
use crate::worker::{CacheThread, Worker};

/// Bounds of the optional cache part; whole sessions are evicted least recently used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CacheLimits {
    max_sessions_per_master: u32,
    max_bytes: u64,
}

impl CacheLimits {
    /// Limits with at least one session and one byte.
    #[must_use]
    pub fn new(max_sessions_per_master: u32, max_bytes: u64) -> Self {
        Self {
            max_sessions_per_master: max_sessions_per_master.max(1),
            max_bytes: max_bytes.max(1),
        }
    }

    /// Cached sessions kept per master.
    #[must_use]
    pub const fn max_sessions_per_master(&self) -> u32 {
        self.max_sessions_per_master
    }

    /// Record bytes kept over all masters.
    #[must_use]
    pub const fn max_bytes(&self) -> u64 {
        self.max_bytes
    }
}

impl Default for CacheLimits {
    /// S3-3 §9.3: 200 sessions per master, 512 MiB.
    fn default() -> Self {
        Self {
            max_sessions_per_master: 200,
            max_bytes: 512 * 1024 * 1024,
        }
    }
}

/// How [`SqliteClientCache::open`] found the file.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OpenOutcome {
    /// Created or opened with the current schema.
    Opened,
    /// The schema did not match this build or SQLite could not read the file:
    /// it was recreated with the outbox and the cache emptied.
    Rebuilt {
        /// Whether the master registry was carried over.
        registry: RebuiltRegistry,
    },
}

/// What a rebuild did with the `masters` table.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RebuiltRegistry {
    /// Every paired master was carried over.
    Kept,
    /// The registry could not be read and every paired master is lost; a warning
    /// is logged.
    Dropped,
}

/// `client.db`: the master registry, the durable outbox and the optional cache.
///
/// Cloning shares one cache thread. Every method blocks the calling thread until
/// the cache thread answers: call it from a blocking boundary (a `spawn_blocking`
/// pool), never from an async executor worker. The cache thread holds the one
/// connection and applies calls in arrival order; each write is one
/// `BEGIN IMMEDIATE` transaction, so another process (CLI and GUI) waits up to
/// `busy_timeout` and then fails with `Busy`. Opening also waits a bounded time
/// for the rebuild lock.
#[derive(Clone)]
pub struct SqliteClientCache {
    inner: Arc<Inner>,
}

struct Inner {
    thread: CacheThread,
    path: PathBuf,
    outcome: OpenOutcome,
}

impl SqliteClientCache {
    /// Removes `path` and its `-wal` and `-shm` sidecars without opening SQLite.
    ///
    /// This discards the registry, outbox and cache even for an incompatible or
    /// corrupt database. Missing files or parents succeed. The `.lock` sidecar
    /// remains in place, preserving its inode; keys and other files are untouched.
    /// An exclusive sidecar lock excludes cooperating opens and rebuilds.
    ///
    /// Blocks on filesystem operations, but never waits for an occupied lock;
    /// async callers must use a blocking boundary. Callers must prevent other
    /// actors from replacing directory entries during this operation. Symlinks,
    /// non-regular target/lock files and parent-directory traversal are rejected.
    ///
    /// # Errors
    ///
    /// `Busy` if another handle holds the lock, `Invalid { field: "path" }` for
    /// unsafe paths, and `Io` for filesystem or lock failures. Unsafe targets are
    /// checked before deletion. A later I/O failure can leave some files removed;
    /// retrying is safe. The lock may have been created even on failure and is
    /// released before returning.
    ///
    /// # Panics
    ///
    /// Does not panic.
    pub fn reset(path: &Path) -> Result<(), Error> {
        crate::reset::reset(path)
    }

    /// Opens or creates `path` with [`CacheLimits::default`].
    ///
    /// # Errors
    ///
    /// As [`SqliteClientCache::open_with`].
    pub fn open(path: &Path) -> Result<Self, Error> {
        Self::open_with(path, CacheLimits::default())
    }

    /// Opens or creates `path` through `open_sqlite` with the client pragmas.
    ///
    /// A schema mismatch (a migration this build does not know, a changed
    /// checksum) or a file SQLite reports as damaged recreates the file: the
    /// registry is read with a lenient migrator, written to a fresh file next to
    /// `path`, and that file replaces `path`; the outbox and the cache are not
    /// carried over. The outcome is then [`OpenOutcome::Rebuilt`]; a registry that
    /// cannot be read is dropped with a logged warning and [`RebuiltRegistry::Dropped`].
    ///
    /// Every handle holds the sidecar `<path>.lock` shared until it closes; a
    /// rebuild takes it exclusively, so it waits for other handles on the file.
    /// A process that finds the file already rebuilt by another one reports
    /// [`OpenOutcome::Opened`].
    ///
    /// # Errors
    ///
    /// - `SchemaMismatch`: the file belongs to another database kind or its
    ///   migration state is inconsistent; the file is left unchanged.
    /// - `Busy`: another handle kept the file open, or a rebuild in another
    ///   process did not finish, within the open's lock wait; the file
    ///   is left unchanged.
    /// - `Misconfigured`: a required pragma is not in effect.
    /// - `Io`: the cache thread, the lock or the rebuild's file operations failed.
    /// - `Busy`, `Database`: SQLite failures.
    ///
    /// # Panics
    ///
    /// Does not panic.
    ///
    /// Blocks until the open finished. A crash during a rebuild leaves either
    /// the old file or the rebuilt one in place.
    pub fn open_with(path: &Path, limits: CacheLimits) -> Result<Self, Error> {
        let (thread, outcome) = CacheThread::start(path.to_path_buf(), limits)?;
        Ok(Self {
            inner: Arc::new(Inner {
                thread,
                path: path.to_path_buf(),
                outcome,
            }),
        })
    }

    /// How the open found the file.
    #[must_use]
    pub fn outcome(&self) -> OpenOutcome {
        self.inner.outcome
    }

    /// The database file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// Reads back the effective pragmas of the connection.
    ///
    /// # Errors
    ///
    /// `Busy`, `Io` or `Database` when the connection cannot be read, `Closed`
    /// after [`SqliteClientCache::close`]. Nothing changes.
    pub fn pragma_report(&self) -> Result<PragmaReport, Error> {
        self.call(|worker| {
            worker
                .block_on(worker.db().pragma_report())
                .map_err(from_open)
        })
    }

    /// Finishes queued calls, closes the connection (checkpointing the WAL) and
    /// joins the cache thread. Later calls on any clone fail with `Closed`.
    ///
    /// # Errors
    ///
    /// `Closed` when the cache thread had panicked.
    pub fn close(&self) -> Result<(), Error> {
        self.inner.thread.stop()
    }

    pub(crate) fn call<T, F>(&self, work: F) -> Result<T, Error>
    where
        T: Send + 'static,
        F: FnOnce(&Worker) -> Result<T, Error> + Send + 'static,
    {
        self.inner.thread.call(work)
    }
}

impl fmt::Debug for SqliteClientCache {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SqliteClientCache")
            .field("path", &self.inner.path)
            .field("outcome", &self.inner.outcome)
            .finish_non_exhaustive()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<SqliteClientCache>();
};
