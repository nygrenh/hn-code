//! The store handle: connections, transactions and construction.
use crate::prelude::*;

use std::path::Path;

use sqlx::{Sqlite, Transaction, migrate::Migrator};
use storage_base::{OpenMode, PragmaReport, Pragmas, SqliteDb, open_sqlite};

use crate::error::from_open;

mod port;

const READ_CONNECTIONS: u32 = 2;

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// A running transaction on either pool.
pub(crate) type Tx = Transaction<'static, Sqlite>;

/// The `MasterStore` over `master.db` (S3-3 §2, §8.7).
///
/// Cloning shares the pools. Writes run on one connection in `BEGIN IMMEDIATE`
/// transactions; reads run on a separate pool and see committed state only.
#[derive(Clone)]
pub struct SqliteMasterStore {
    reader: SqliteDb,
    writer: SqliteDb,
}

impl SqliteMasterStore {
    /// Opens `master.db` through `open_sqlite`, with the master pragmas on every
    /// connection and the migrations applied or validated.
    ///
    /// [`OpenMode::Create`] creates a missing file, [`OpenMode::Existing`] requires it,
    /// and [`OpenMode::ReadOnly`] also requires it fully migrated; port writes on a
    /// read-only store fail with `Database`.
    ///
    /// # Errors
    ///
    /// - `SchemaMismatch`: wrong `application_id`, or an applied migration this build
    ///   does not know or whose checksum differs.
    /// - `Misconfigured`: a required pragma is not in effect after connect.
    /// - `NotFound` on `Master`: the mode requires the file and it is missing.
    /// - `Busy`, `Io`, `Database`: SQLite or filesystem failures.
    ///
    /// On error no pool stays open. `Create` may have created the file, and migrations
    /// applied before a failure stay applied; retrying is the recovery path.
    ///
    /// # Panics
    ///
    /// Does not panic.
    ///
    /// The caller owns the deadline. Cancellation is observed at connect, pragma and
    /// migration await points, and dropping the future drops the pools.
    pub async fn open(path: &Path, mode: OpenMode) -> Result<Self, catalog::Error> {
        let writer = open_sqlite(path, mode, &Pragmas::master(), &MIGRATOR)
            .await
            .map_err(from_open)?;
        let read_pragmas = Pragmas::master().with_max_connections(READ_CONNECTIONS);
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
    pub async fn pragma_reports(&self) -> Result<[PragmaReport; 2], catalog::Error> {
        let writer = self.writer.pragma_report().await.map_err(from_open)?;
        let reader = self.reader.pragma_report().await.map_err(from_open)?;
        Ok([writer, reader])
    }

    /// Starts a read transaction, giving a multi-query read one snapshot.
    pub(crate) async fn begin_read(&self) -> StoreResult<Tx> {
        self.reader.pool().begin().await.sql(CatalogEntity::Master)
    }

    /// Starts a write transaction holding the write lock from its first statement.
    pub(crate) async fn begin_write(&self) -> StoreResult<Tx> {
        self.writer
            .pool()
            .begin_with("BEGIN IMMEDIATE")
            .await
            .sql(CatalogEntity::Master)
    }
}

impl std::fmt::Debug for SqliteMasterStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SqliteMasterStore")
            .field("path", &self.writer.path())
            .field("mode", &self.writer.mode())
            .finish_non_exhaustive()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<SqliteMasterStore>();
};
