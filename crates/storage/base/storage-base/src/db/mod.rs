use crate::prelude::*;

use crate::error_map::classify_sqlx;
use sqlx::SqlitePool;
use std::{fmt, path::Path, path::PathBuf};

/// An opened, migrated hn-code SQLite database.
///
/// Wraps the pool so ordinary APIs never expose it; adapter crates reach it
/// through [`SqliteDb::pool`] for compile-time checked queries.
#[derive(Clone)]
pub struct SqliteDb {
    pool: SqlitePool,
    path: PathBuf,
    mode: OpenMode,
    application_id: ApplicationId,
}

/// Effective pragma values read back from one pooled connection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PragmaReport {
    /// Database file is in WAL mode (from the file header).
    pub wal: bool,
    pub foreign_keys: bool,
    /// Raw `synchronous` level: 1 = NORMAL, 2 = FULL.
    pub synchronous: i64,
    pub busy_timeout_ms: i64,
    pub journal_size_limit: i64,
    pub trusted_schema: bool,
    pub application_id: i64,
}

impl SqliteDb {
    pub(crate) fn new(
        pool: SqlitePool,
        path: PathBuf,
        mode: OpenMode,
        application_id: ApplicationId,
    ) -> Self {
        Self {
            pool,
            path,
            mode,
            application_id,
        }
    }

    /// The underlying pool, for adapter crates' `query!` macros only.
    #[must_use]
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub fn mode(&self) -> OpenMode {
        self.mode
    }

    #[must_use]
    pub fn application_id(&self) -> ApplicationId {
        self.application_id
    }

    /// Reads the effective pragmas from one pooled connection.
    ///
    /// # Errors
    ///
    /// `Busy` if no connection is available in time, `Database` or `Io` for
    /// other SQLite failures. No state is changed. Cancel-safe: the acquired
    /// connection is returned on drop.
    pub async fn pragma_report(&self) -> Result<PragmaReport, Error> {
        read_pragmas(&self.pool, &self.path).await
    }

    /// Closes all pooled connections and waits for them to finish.
    pub async fn close(&self) {
        self.pool.close().await;
    }
}

impl fmt::Debug for SqliteDb {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SqliteDb")
            .field("path", &self.path)
            .field("mode", &self.mode)
            .field("application_id", &self.application_id)
            .field("closed", &self.pool.is_closed())
            .finish_non_exhaustive()
    }
}

pub(crate) async fn read_pragmas(pool: &SqlitePool, path: &Path) -> Result<PragmaReport, Error> {
    let read = |error| classify_sqlx(error, "cannot read sqlite pragmas");
    let wal = is_wal(path).await?;
    let mut conn = pool.acquire().await.map_err(read)?;
    // `PRAGMA journal_mode` has no checked column type; WAL comes from the file header.
    let foreign_keys = sqlx::query_scalar!("PRAGMA foreign_keys")
        .fetch_one(&mut *conn)
        .await
        .map_err(read)?;
    let synchronous = sqlx::query_scalar!("PRAGMA synchronous")
        .fetch_one(&mut *conn)
        .await
        .map_err(read)?;
    let busy_timeout_ms = sqlx::query_scalar!("PRAGMA busy_timeout")
        .fetch_one(&mut *conn)
        .await
        .map_err(read)?;
    let journal_size_limit = sqlx::query_scalar!("PRAGMA journal_size_limit")
        .fetch_one(&mut *conn)
        .await
        .map_err(read)?;
    let trusted_schema = sqlx::query_scalar!("PRAGMA trusted_schema")
        .fetch_one(&mut *conn)
        .await
        .map_err(read)?;
    let application_id = sqlx::query_scalar!("PRAGMA application_id")
        .fetch_one(&mut *conn)
        .await
        .map_err(read)?;
    Ok(PragmaReport {
        wal,
        foreign_keys: present(foreign_keys)? == 1,
        synchronous: present(synchronous)?,
        busy_timeout_ms: present(busy_timeout_ms)?,
        journal_size_limit: present(journal_size_limit)?,
        trusted_schema: present(trusted_schema)? == 1,
        application_id: present(application_id)?,
    })
}

fn present(value: Option<i64>) -> Result<i64, Error> {
    value.ok_or_else(|| storage_err!(Database, "sqlite pragma returned no value"))
}

/// Header bytes 18 and 19 are both 2 when the file is in WAL mode.
async fn is_wal(path: &Path) -> Result<bool, Error> {
    use std::io::Read;
    let path = path.to_path_buf();
    let header = tokio::task::spawn_blocking(move || {
        let mut header = [0_u8; 20];
        std::fs::File::open(path)?.read_exact(&mut header)?;
        Ok::<_, std::io::Error>(header)
    })
    .await
    .map_err(|error| storage_err!(Io, "header read task failed", error))?
    .map_err(|error| storage_err!(Io, "cannot read sqlite header", error))?;
    Ok(header[18] == 2 && header[19] == 2)
}
