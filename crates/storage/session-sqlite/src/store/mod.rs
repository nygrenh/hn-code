//! The store handle: connections, transactions and construction.
use crate::prelude::*;

use std::{ffi::OsString, fs::OpenOptions, io, path::Path};

use session::{ConflictCurrent, OpenMode as SessionOpenMode, SessionCommit, SessionMeta};
use sqlx::{Sqlite, Transaction, migrate::Migrator};
use storage_base::{OpenMode, PragmaReport, Pragmas, SqliteDb, open_sqlite};

use crate::error::{conflict, from_io, from_open};

mod port;

const READ_CONNECTIONS: u32 = 2;

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// A running transaction on either pool.
pub(crate) type Tx = Transaction<'static, Sqlite>;

/// Opens session databases: the `SessionStore` over `sessions/<id>/session.db`.
///
/// Holds no state, so one value serves every session.
#[derive(Clone, Copy, Debug, Default)]
pub struct SqliteSessionStore;

impl SqliteSessionStore {
    /// Returns the store.
    pub const fn new() -> Self {
        Self
    }

    /// Creates the database at `path` and writes the session's first rows and `genesis`
    /// in one transaction, with `session_meta`, a fence-0 clean lease, `queue_meta` and an
    /// absent `workspace`.
    ///
    /// # Errors
    ///
    /// - `Conflict` on `Session`: `path` already holds a database.
    /// - `SchemaMismatch`, `Misconfigured`: as [`open`](Self::open).
    /// - `Busy`, `Io`, `Database`, `Corrupt`: SQLite or filesystem failures.
    ///
    /// After an `Err` no file made by this call is left, except when cleanup itself fails.
    ///
    /// # Panics
    ///
    /// Does not panic.
    ///
    /// The caller owns the deadline. Dropping the future before `COMMIT` rolls back and
    /// may leave an empty reservation file; a later create reports `Conflict` for that
    /// path rather than adopting another creator's reservation.
    pub async fn create(
        path: &Path,
        meta: SessionMeta,
        genesis: SessionCommit,
    ) -> StoreResult<SqliteSessionDb> {
        reserve_database(path).await?;
        let db = match SqliteSessionDb::connect(path, OpenMode::Create).await {
            Ok(db) => db,
            Err(error) => {
                remove_database(path).await;
                return Err(error);
            }
        };
        match db.write_new(meta, genesis).await {
            Ok(()) => Ok(db),
            Err(error) => {
                db.close().await;
                remove_database(path).await;
                Err(error)
            }
        }
    }

    /// Opens an existing database through `open_sqlite`, with the session pragmas on every
    /// connection, and applies or validates migrations.
    ///
    /// # Errors
    ///
    /// - `NotFound` on `Session`: the file is missing.
    /// - `SchemaMismatch`: wrong `application_id`, or an applied migration this build does
    ///   not know or whose checksum differs.
    /// - `Misconfigured`: a required pragma is not in effect after connect.
    /// - `Busy`, `Io`, `Database`: SQLite or filesystem failures.
    ///
    /// On error no pool stays open.
    ///
    /// # Panics
    ///
    /// Does not panic.
    ///
    /// The caller owns the deadline. Dropping the future drops the pools.
    pub async fn open(path: &Path, mode: SessionOpenMode) -> StoreResult<SqliteSessionDb> {
        let mode = match mode {
            SessionOpenMode::Writer => OpenMode::Existing,
            SessionOpenMode::ReadOnly => OpenMode::ReadOnly,
        };
        SqliteSessionDb::connect(path, mode).await
    }
}

/// One session database: a single writer connection and a read pool (S3-3 §8.7).
///
/// Implements `SessionDb`, whose rustdoc holds the deadline, cancellation and atomicity
/// contract. On a read-only database every write fails with `Database`.
#[derive(Clone)]
pub struct SqliteSessionDb {
    reader: SqliteDb,
    writer: SqliteDb,
}

impl SqliteSessionDb {
    async fn connect(path: &Path, mode: OpenMode) -> StoreResult<Self> {
        let writer = open_sqlite(path, mode, &Pragmas::session(), &MIGRATOR)
            .await
            .map_err(from_open)?;
        let read_pragmas = Pragmas::session().with_max_connections(READ_CONNECTIONS);
        match open_sqlite(path, OpenMode::ReadOnly, &read_pragmas, &MIGRATOR).await {
            Ok(reader) => Ok(Self { reader, writer }),
            Err(error) => {
                writer.close().await;
                Err(from_open(error))
            }
        }
    }

    /// Closes both pools and waits for their connections to finish, which checkpoints
    /// the WAL. Later port calls fail with `Database`.
    ///
    /// The caller owns the deadline. Dropping the future leaves the pools closing.
    pub async fn close(&self) {
        self.reader.close().await;
        self.writer.close().await;
    }

    /// Reads back the effective pragmas of the writer and of one reader connection.
    ///
    /// # Errors
    ///
    /// `Busy`, `Io` or `Database` when a connection cannot be read. Nothing changes.
    ///
    /// # Panics
    ///
    /// Does not panic.
    ///
    /// The caller owns the deadline, and dropping the future returns the connections.
    pub async fn pragma_reports(&self) -> StoreResult<[PragmaReport; 2]> {
        let writer = self.writer.pragma_report().await.map_err(from_open)?;
        let reader = self.reader.pragma_report().await.map_err(from_open)?;
        Ok([writer, reader])
    }

    /// Starts a read transaction, giving a multi-query read one snapshot.
    pub(crate) async fn begin_read(&self) -> StoreResult<Tx> {
        self.reader.pool().begin().await.sql(SessionEntity::Session)
    }

    /// Starts a write transaction holding the write lock, with deferred foreign keys
    /// because rows of one commit reference each other.
    pub(crate) async fn begin_write(&self) -> StoreResult<Tx> {
        let mut tx = self
            .writer
            .pool()
            .begin_with("BEGIN IMMEDIATE")
            .await
            .sql(SessionEntity::Session)?;
        sqlx::query!("PRAGMA defer_foreign_keys = ON")
            .execute(&mut *tx)
            .await
            .sql(SessionEntity::Session)?;
        Ok(tx)
    }
}

impl std::fmt::Debug for SqliteSessionDb {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SqliteSessionDb")
            .field("path", &self.writer.path())
            .field("mode", &self.writer.mode())
            .finish_non_exhaustive()
    }
}

/// Reserves the database path atomically so only its owner may clean up a failed create.
async fn reserve_database(path: &Path) -> StoreResult<()> {
    let path = path.to_path_buf();
    let result = tokio::task::spawn_blocking(move || {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map(|_| ())
    })
    .await
    .map_err(|error| {
        from_io(io::Error::other(format!(
            "database reservation task failed: {error}"
        )))
    })?;
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(conflict(
            SessionEntity::Session,
            "path",
            ConflictCurrent::Unspecified,
            "the path already holds a database",
        )),
        Err(error) => Err(from_io(error)),
    }
}

/// Removes a failed create's files. The original error matters more than a failed removal.
async fn remove_database(path: &Path) {
    let with_suffix = |suffix: &str| {
        let mut name = OsString::from(path);
        name.push(suffix);
        name
    };
    for file in [path.into(), with_suffix("-wal"), with_suffix("-shm")] {
        if tokio::fs::remove_file(&file).await.is_err() {
            continue;
        }
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<SqliteSessionStore>();
    assert_send_sync::<SqliteSessionDb>();
};
