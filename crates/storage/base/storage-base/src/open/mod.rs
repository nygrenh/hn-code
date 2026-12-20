use crate::prelude::*;

use crate::db::read_pragmas;
use crate::error_map::{classify_migrate, classify_sqlx};
use sqlx::{
    SqlitePool,
    migrate::{Migrate, Migrator},
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};
use std::path::Path;

/// How [`open_sqlite`] treats the database file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenMode {
    /// Create the file (stamping `application_id`) if missing, then migrate.
    Create,
    /// The file must exist; it is migrated forward if behind.
    Existing,
    /// The file must exist and be fully migrated; nothing is written.
    ReadOnly,
}

/// Opens a hn-code SQLite database with the required pragmas on every pooled
/// connection, verifies `application_id` and migrations, and returns it.
///
/// Pragmas set on every connection: `journal_mode=WAL`, `synchronous` per
/// [`Pragmas`], `foreign_keys=ON`, `busy_timeout`, `trusted_schema=OFF`,
/// `journal_size_limit`. They are read back after connect.
///
/// # Errors
///
/// - `NotFound`: `Existing` or `ReadOnly` and the file is missing.
/// - `SchemaMismatch`: wrong `application_id`; an applied migration unknown
///   to `migrator` or with a different checksum; in `ReadOnly`, a pending
///   migration.
/// - `Misconfigured`: a required pragma is not in effect after connect.
/// - `Busy`, `Io`, `Database`: SQLite or filesystem failures.
///
/// On error no pool is left open. `Create` may have created the file and
/// stamped `application_id`; migrations applied before a failing one stay
/// applied, so retrying is the recovery path.
///
/// # Panics
///
/// Does not panic.
///
/// The caller owns the deadline. Cancellation is observed at connect,
/// pragma and migration await points; dropping the future drops the pool.
pub async fn open_sqlite(
    path: &Path,
    mode: OpenMode,
    pragmas: &Pragmas,
    migrator: &Migrator,
) -> Result<SqliteDb, Error> {
    let metadata = file_metadata(path).await?;
    if mode != OpenMode::Create && !metadata.as_ref().is_some_and(std::fs::Metadata::is_file) {
        return Err(storage_err!(NotFound, "database file does not exist"));
    }
    if mode == OpenMode::Create && metadata.as_ref().is_none_or(|metadata| metadata.len() == 0) {
        stamp_application_id(path, pragmas).await?;
    }

    let options = connect_options(path, mode, pragmas);
    let pool = SqlitePoolOptions::new()
        .max_connections(pragmas.max_connections())
        .connect_with(options)
        .await
        .map_err(|error| classify_sqlx(error, "cannot open sqlite database"))?;

    match prepare(&pool, path, mode, pragmas, migrator).await {
        Ok(()) => Ok(SqliteDb::new(
            pool,
            path.to_path_buf(),
            mode,
            pragmas.application_id(),
        )),
        Err(error) => {
            pool.close().await;
            Err(error)
        }
    }
}

async fn file_metadata(path: &Path) -> Result<Option<std::fs::Metadata>, Error> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || match std::fs::metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    })
    .await
    .map_err(|error| storage_err!(Io, "filesystem metadata task failed", error))?
    .map_err(|error| storage_err!(Io, "cannot inspect sqlite database path", error))
}

fn base_options(path: &Path) -> SqliteConnectOptions {
    SqliteConnectOptions::new().filename(path)
}

fn connect_options(path: &Path, mode: OpenMode, pragmas: &Pragmas) -> SqliteConnectOptions {
    let synchronous = match pragmas.synchronous() {
        Synchronous::Full => SqliteSynchronous::Full,
        Synchronous::Normal => SqliteSynchronous::Normal,
    };
    base_options(path)
        .create_if_missing(mode == OpenMode::Create)
        .read_only(mode == OpenMode::ReadOnly)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(synchronous)
        .foreign_keys(true)
        .busy_timeout(pragmas.busy_timeout())
        .pragma("trusted_schema", "OFF")
        .pragma(
            "journal_size_limit",
            pragmas.journal_size_limit().to_string(),
        )
}

/// Writes `application_id` into a new file. The id cannot be a bound
/// parameter or a checked query, so it goes through connect options once.
async fn stamp_application_id(path: &Path, pragmas: &Pragmas) -> Result<(), Error> {
    let options = base_options(path)
        .create_if_missing(true)
        .pragma("application_id", pragmas.application_id().get().to_string());
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .map_err(|error| classify_sqlx(error, "cannot create sqlite database"))?;
    pool.close().await;
    Ok(())
}

async fn prepare(
    pool: &SqlitePool,
    path: &Path,
    mode: OpenMode,
    pragmas: &Pragmas,
    migrator: &Migrator,
) -> Result<(), Error> {
    let report = read_pragmas(pool, path).await?;
    if report.application_id != i64::from(pragmas.application_id().get()) {
        return Err(storage_err!(
            SchemaMismatch,
            "database application_id does not match this database kind"
        ));
    }
    verify_pragmas(&report, pragmas)?;
    match mode {
        OpenMode::Create | OpenMode::Existing => migrator.run(pool).await.map_err(classify_migrate),
        OpenMode::ReadOnly => verify_migrated(pool, migrator).await,
    }
}

fn verify_pragmas(report: &PragmaReport, pragmas: &Pragmas) -> Result<(), Error> {
    let synchronous = match pragmas.synchronous() {
        Synchronous::Normal => 1,
        Synchronous::Full => 2,
    };
    let busy_ms = i64::try_from(pragmas.busy_timeout().as_millis()).unwrap_or(i64::MAX);
    let journal_size_limit = i64::try_from(pragmas.journal_size_limit()).map_err(|error| {
        storage_err!(
            Misconfigured,
            "journal_size_limit does not fit sqlite",
            error
        )
    })?;
    let ok = report.wal
        && report.foreign_keys
        && report.synchronous == synchronous
        && report.busy_timeout_ms == busy_ms
        && report.journal_size_limit == journal_size_limit
        && !report.trusted_schema;
    if ok {
        Ok(())
    } else {
        Err(storage_err!(
            Misconfigured,
            "a required sqlite pragma is not in effect"
        ))
    }
}

/// Read-only check: applied set equals the migrator's, checksums included.
async fn verify_migrated(pool: &SqlitePool, migrator: &Migrator) -> Result<(), Error> {
    let mut conn = pool
        .acquire()
        .await
        .map_err(|error| classify_sqlx(error, "cannot read applied migrations"))?;
    let applied = (*conn)
        .list_applied_migrations(&migrator.table_name)
        .await
        .map_err(|error| storage_err!(SchemaMismatch, "cannot read applied migrations", error))?;
    let known = |version| {
        migrator.iter().find(|migration| {
            migration.version == version && !migration.migration_type.is_down_migration()
        })
    };
    for applied in &applied {
        match known(applied.version) {
            None => {
                return Err(storage_err!(
                    SchemaMismatch,
                    "database has a migration this build does not know"
                ));
            }
            Some(migration) if migration.checksum != applied.checksum => {
                return Err(storage_err!(
                    SchemaMismatch,
                    "applied migration checksum differs"
                ));
            }
            Some(_) => {}
        }
    }
    let pending = migrator
        .iter()
        .filter(|migration| !migration.migration_type.is_down_migration())
        .any(|migration| applied.iter().all(|a| a.version != migration.version));
    if pending {
        return Err(storage_err!(
            SchemaMismatch,
            "database has pending migrations and is opened read-only"
        ));
    }
    Ok(())
}
