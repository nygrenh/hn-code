//! Translation of SQLite failures and stored-value problems into catalog kinds.
use crate::prelude::*;

use catalog::ErrorKind as CatalogKind;
use error_base::{HnCodeError, translate};

/// The result type of every port operation.
pub(crate) type StoreResult<T> = Result<T, catalog::Error>;

const SQLITE_BUSY: i32 = 5;
const SQLITE_CONSTRAINT: i32 = 19;
const SQLITE_CONSTRAINT_PRIMARYKEY: i32 = 1555;
const SQLITE_CONSTRAINT_UNIQUE: i32 = 2067;
const SQLITE_LOCKED: i32 = 6;

/// Classifies an sqlx failure while `entity` is being read or written.
pub(crate) trait SqlResult<T> {
    /// Maps lock waits to `Busy`, unexpected constraint violations to `Corrupt` and
    /// the rest to `Io` or `Database`, keeping the source.
    #[track_caller]
    fn sql(self, entity: CatalogEntity) -> StoreResult<T>;

    /// Like [`Self::sql`], but a uniqueness violation on a listed `table.column` is
    /// `Conflict` on the paired field.
    #[track_caller]
    fn sql_unique(self, entity: CatalogEntity, columns: &[(&str, &'static str)]) -> StoreResult<T>;
}

/// Reports a stored value that fails domain validation as `Corrupt`.
pub(crate) trait StoredResult<T> {
    /// Translates the failure, keeping it as the source.
    #[track_caller]
    fn stored(self, entity: CatalogEntity, detail: &'static str) -> StoreResult<T>;
}

impl<T> SqlResult<T> for Result<T, sqlx::Error> {
    #[track_caller]
    fn sql(self, entity: CatalogEntity) -> StoreResult<T> {
        match self {
            Ok(value) => Ok(value),
            Err(error) => Err(classify(error, entity)),
        }
    }

    #[track_caller]
    fn sql_unique(self, entity: CatalogEntity, columns: &[(&str, &'static str)]) -> StoreResult<T> {
        match self {
            Ok(value) => Ok(value),
            Err(error) => match unique_field(&error, columns) {
                Some(field) => Err(translate::<Error, catalog::Error>(
                    master_sqlite_err!(Sqlite, "uniqueness violation", error),
                    CatalogKind::Conflict { entity, field },
                    format!("{field} is already taken"),
                )),
                None => Err(classify(error, entity)),
            },
        }
    }
}

impl<T, E: HnCodeError> StoredResult<T> for Result<T, E> {
    #[track_caller]
    fn stored(self, entity: CatalogEntity, detail: &'static str) -> StoreResult<T> {
        match self {
            Ok(value) => Ok(value),
            Err(error) => Err(translate::<E, catalog::Error>(
                error,
                CatalogKind::Corrupt { entity, detail },
                format!("stored value is invalid: {detail}"),
            )),
        }
    }
}

/// Builds `Conflict` on `field`.
#[track_caller]
pub(crate) fn conflict(
    entity: CatalogEntity,
    field: &'static str,
    message: &'static str,
) -> catalog::Error {
    translate::<Error, catalog::Error>(
        master_sqlite_err!(Rejected, message),
        CatalogKind::Conflict { entity, field },
        message,
    )
}

/// Builds `Corrupt`.
#[track_caller]
pub(crate) fn corrupt(entity: CatalogEntity, detail: &'static str) -> catalog::Error {
    translate::<Error, catalog::Error>(
        master_sqlite_err!(StoredValue, detail),
        CatalogKind::Corrupt { entity, detail },
        format!("stored value is invalid: {detail}"),
    )
}

/// Maps a failure of `open_sqlite` onto the catalog's construction kinds.
#[track_caller]
pub(crate) fn from_open(error: storage_base::Error) -> catalog::Error {
    use storage_base::ErrorKind as Open;
    let kind = match error.kind() {
        Open::Busy => CatalogKind::Busy,
        Open::Io => CatalogKind::Io,
        Open::Misconfigured => CatalogKind::Misconfigured,
        Open::NotFound => CatalogKind::NotFound {
            entity: CatalogEntity::Master,
        },
        Open::SchemaMismatch => CatalogKind::SchemaMismatch,
        Open::Database => CatalogKind::Database,
    };
    translate::<storage_base::Error, catalog::Error>(error, kind, "cannot open the master database")
}

/// Builds `IdempotencyConflict`.
#[track_caller]
pub(crate) fn idempotency_conflict() -> catalog::Error {
    let message = "idempotency key was already used";
    translate::<Error, catalog::Error>(
        master_sqlite_err!(Rejected, message),
        CatalogKind::IdempotencyConflict,
        message,
    )
}

/// Builds `Invalid` on `field`.
#[track_caller]
pub(crate) fn invalid(field: &'static str, message: &'static str) -> catalog::Error {
    translate::<Error, catalog::Error>(
        master_sqlite_err!(Rejected, message),
        CatalogKind::Invalid { field },
        message,
    )
}

/// Builds `NotFound`.
#[track_caller]
pub(crate) fn not_found(entity: CatalogEntity) -> catalog::Error {
    let message = "catalog row does not exist";
    translate::<Error, catalog::Error>(
        master_sqlite_err!(Rejected, message),
        CatalogKind::NotFound { entity },
        message,
    )
}

#[track_caller]
fn classify(error: sqlx::Error, entity: CatalogEntity) -> catalog::Error {
    let code = sqlite_code(&error);
    let (kind, message) = match (&error, code.map(|code| code & 0xff)) {
        (sqlx::Error::Io(_), _) => (CatalogKind::Io, "master database i/o failed"),
        (sqlx::Error::PoolTimedOut, _) | (_, Some(SQLITE_BUSY | SQLITE_LOCKED)) => {
            (CatalogKind::Busy, "master database is busy")
        }
        (_, Some(SQLITE_CONSTRAINT)) => (
            CatalogKind::Corrupt {
                entity,
                detail: "row violates a schema constraint",
            },
            "row violates a schema constraint",
        ),
        _ => (CatalogKind::Database, "master database operation failed"),
    };
    translate::<Error, catalog::Error>(
        master_sqlite_err!(Sqlite, "sqlite operation failed", error),
        kind,
        message,
    )
}

fn sqlite_code(error: &sqlx::Error) -> Option<i32> {
    let sqlx::Error::Database(database) = error else {
        return None;
    };
    database.code()?.parse().ok()
}

fn unique_field(error: &sqlx::Error, columns: &[(&str, &'static str)]) -> Option<&'static str> {
    let code = sqlite_code(error)?;
    if !matches!(
        code,
        SQLITE_CONSTRAINT_UNIQUE | SQLITE_CONSTRAINT_PRIMARYKEY
    ) {
        return None;
    }
    let sqlx::Error::Database(database) = error else {
        return None;
    };
    let message = database.message();
    columns
        .iter()
        .find(|(column, _)| message.ends_with(column))
        .map(|(_, field)| *field)
}
