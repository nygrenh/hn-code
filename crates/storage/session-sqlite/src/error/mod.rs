//! Translation of SQLite failures and stored-value problems into session kinds.
use crate::prelude::*;

use error_base::{HnCodeError, translate};
use session::{ConflictCurrent, ErrorKind as SessionKind};

/// The result type of every port operation.
pub(crate) type StoreResult<T> = Result<T, session::Error>;

const SQLITE_BUSY: i32 = 5;
const SQLITE_CONSTRAINT: i32 = 19;
const SQLITE_LOCKED: i32 = 6;

/// Classifies an sqlx failure while `entity` is being read or written.
pub(crate) trait SqlResult<T> {
    /// Maps lock waits to `Busy`, constraint violations to `Corrupt` and the rest to
    /// `Io` or `Database`, keeping the source.
    #[track_caller]
    fn sql(self, entity: SessionEntity) -> StoreResult<T>;
}

/// Reports a stored value that fails domain validation as `Corrupt`.
pub(crate) trait StoredResult<T> {
    /// Translates the failure, keeping it as the source.
    #[track_caller]
    fn stored(self, entity: SessionEntity, detail: &'static str) -> StoreResult<T>;
}

impl<T> SqlResult<T> for Result<T, sqlx::Error> {
    #[track_caller]
    fn sql(self, entity: SessionEntity) -> StoreResult<T> {
        match self {
            Ok(value) => Ok(value),
            Err(error) => Err(classify(error, entity)),
        }
    }
}

impl<T, E: HnCodeError> StoredResult<T> for Result<T, E> {
    #[track_caller]
    fn stored(self, entity: SessionEntity, detail: &'static str) -> StoreResult<T> {
        match self {
            Ok(value) => Ok(value),
            Err(error) => Err(translate::<E, session::Error>(
                error,
                SessionKind::Corrupt { entity, detail },
                format!("stored {entity} is invalid: {detail}"),
            )),
        }
    }
}

/// Builds `Conflict` on `field`.
#[track_caller]
pub(crate) fn conflict(
    entity: SessionEntity,
    field: &'static str,
    current: ConflictCurrent,
    message: &'static str,
) -> session::Error {
    translate::<Error, session::Error>(
        session_sqlite_err!(Rejected, message),
        SessionKind::Conflict {
            entity,
            field,
            current,
        },
        message,
    )
}

/// Builds `Corrupt`.
#[track_caller]
pub(crate) fn corrupt(entity: SessionEntity, detail: &'static str) -> session::Error {
    translate::<Error, session::Error>(
        session_sqlite_err!(StoredValue, detail),
        SessionKind::Corrupt { entity, detail },
        format!("stored {entity} is invalid: {detail}"),
    )
}

/// Builds `FenceLost`.
#[track_caller]
pub(crate) fn fence_lost() -> session::Error {
    let message = "actor lease fence changed";
    translate::<Error, session::Error>(
        session_sqlite_err!(Rejected, message),
        SessionKind::FenceLost,
        message,
    )
}

/// Builds `IdempotencyConflict`.
#[track_caller]
pub(crate) fn idempotency_conflict() -> session::Error {
    let message = "idempotency key was used for another command";
    translate::<Error, session::Error>(
        session_sqlite_err!(Rejected, message),
        SessionKind::IdempotencyConflict,
        message,
    )
}

/// Builds `InvalidValue` for a value no column can hold.
#[track_caller]
pub(crate) fn invalid(field: &'static str) -> session::Error {
    translate::<Error, session::Error>(
        session_sqlite_err!(Rejected, field),
        SessionKind::InvalidValue { field },
        format!("{field} does not fit its column"),
    )
}

/// Builds `LimitExceeded`.
#[track_caller]
pub(crate) fn limit_exceeded(limit: session::SessionLimit) -> session::Error {
    translate::<Error, session::Error>(
        session_sqlite_err!(Rejected, "storage bound exceeded"),
        SessionKind::LimitExceeded { limit },
        format!("{limit} limit reached"),
    )
}

/// Builds `NotFound`.
#[track_caller]
pub(crate) fn not_found(entity: SessionEntity) -> session::Error {
    translate::<Error, session::Error>(
        session_sqlite_err!(Rejected, "row does not exist"),
        SessionKind::NotFound { entity },
        format!("no such {entity}"),
    )
}

/// Maps a failure of `open_sqlite` onto the session's construction kinds.
#[track_caller]
pub(crate) fn from_open(error: storage_base::Error) -> session::Error {
    use storage_base::ErrorKind as Open;
    let kind = match error.kind() {
        Open::Busy => SessionKind::Busy,
        Open::Io => SessionKind::Io,
        Open::Misconfigured => SessionKind::Misconfigured,
        Open::NotFound => SessionKind::NotFound {
            entity: SessionEntity::Session,
        },
        Open::SchemaMismatch => SessionKind::SchemaMismatch,
        Open::Database => SessionKind::Database,
    };
    translate::<storage_base::Error, session::Error>(
        error,
        kind,
        "cannot open the session database",
    )
}

/// Maps a filesystem failure to `Io`.
#[track_caller]
pub(crate) fn from_io(error: std::io::Error) -> session::Error {
    translate::<Error, session::Error>(
        session_sqlite_err!(Sqlite, "session database path failed", error),
        SessionKind::Io,
        "session database path failed",
    )
}

#[track_caller]
fn classify(error: sqlx::Error, entity: SessionEntity) -> session::Error {
    let code = sqlite_code(&error);
    let (kind, message) = match (&error, code.map(|code| code & 0xff)) {
        (sqlx::Error::Io(_), _) => (SessionKind::Io, "session database i/o failed"),
        (sqlx::Error::PoolTimedOut, _) | (_, Some(SQLITE_BUSY | SQLITE_LOCKED)) => {
            (SessionKind::Busy, "session database is busy")
        }
        (_, Some(SQLITE_CONSTRAINT)) => (
            SessionKind::Corrupt {
                entity,
                detail: "row violates a schema constraint",
            },
            "row violates a schema constraint",
        ),
        _ => (SessionKind::Database, "session database operation failed"),
    };
    translate::<Error, session::Error>(
        session_sqlite_err!(Sqlite, "sqlite operation failed", error),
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
