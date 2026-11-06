use crate::prelude::*;
use sqlx::migrate::MigrateError;

const SQLITE_BUSY: i32 = 5;
const SQLITE_LOCKED: i32 = 6;

/// Classifies an sqlx error: lock contention becomes `Busy`, I/O `Io`, the
/// rest `Database`. The source chain is kept.
#[track_caller]
pub(crate) fn classify_sqlx(error: sqlx::Error, message: &str) -> Error {
    match &error {
        sqlx::Error::Io(_) => storage_err!(Io, message, error),
        sqlx::Error::PoolTimedOut => storage_err!(Busy, message, error),
        sqlx::Error::Database(db) if is_busy(db.code().as_deref()) => {
            storage_err!(Busy, message, error)
        }
        _ => storage_err!(Database, message, error),
    }
}

fn is_busy(code: Option<&str>) -> bool {
    // Extended result codes keep the primary code in the low byte.
    code.and_then(|code| code.parse::<i32>().ok())
        .is_some_and(|code| matches!(code & 0xff, SQLITE_BUSY | SQLITE_LOCKED))
}

/// Maps migrator failures: anything about the applied set is a schema
/// mismatch; SQL execution failures are classified normally.
#[track_caller]
pub(crate) fn classify_migrate(error: MigrateError) -> Error {
    match error {
        MigrateError::Execute(inner) => classify_sqlx(inner, "migration failed"),
        MigrateError::VersionMissing(_) => storage_err!(
            SchemaMismatch,
            "database has a migration this build does not know",
            error
        ),
        MigrateError::VersionMismatch(_) => {
            storage_err!(SchemaMismatch, "applied migration checksum differs", error)
        }
        MigrateError::Dirty(_) | MigrateError::VersionNotPresent(_) => {
            storage_err!(SchemaMismatch, "migration state is inconsistent", error)
        }
        other => storage_err!(Database, "migration failed", other),
    }
}
