//! Classification of SQLite and stored-value failures, and their port translation.
use crate::prelude::*;

use error_base::translate;

const SQLITE_BUSY: i32 = 5;
const SQLITE_CONSTRAINT: i32 = 19;
const SQLITE_CONSTRAINT_UNIQUE: i32 = 2067;
const SQLITE_LOCKED: i32 = 6;

/// Classifies an sqlx failure.
pub(crate) trait SqlResult<T> {
    /// Lock waits become `Busy`, unexpected constraint violations `Corrupt`, the
    /// rest `Io` or `Database`; the source is kept.
    #[track_caller]
    fn sql(self) -> Result<T, Error>;

    /// Like [`Self::sql`], but a uniqueness violation is `Conflict`.
    #[track_caller]
    fn sql_unique(self, message: &'static str) -> Result<T, Error>;
}

/// Reports a stored value that fails validation as `Corrupt`.
pub(crate) trait StoredResult<T> {
    #[track_caller]
    fn stored(self, detail: &'static str) -> Result<T, Error>;
}

impl<T> SqlResult<T> for Result<T, sqlx::Error> {
    #[track_caller]
    fn sql(self) -> Result<T, Error> {
        self.map_err(classify)
    }

    #[track_caller]
    fn sql_unique(self, message: &'static str) -> Result<T, Error> {
        match self {
            Ok(value) => Ok(value),
            Err(error) if sqlite_code(&error) == Some(SQLITE_CONSTRAINT_UNIQUE) => {
                Err(client_cache_err!(Conflict, message, error))
            }
            Err(error) => Err(classify(error)),
        }
    }
}

impl<T, E> StoredResult<T> for Result<T, E>
where
    E: std::error::Error + Send + Sync + 'static,
{
    #[track_caller]
    fn stored(self, detail: &'static str) -> Result<T, Error> {
        self.map_err(|error| {
            client_cache_err!(Corrupt { detail }, "stored value is invalid", error)
        })
    }
}

/// Builds `Corrupt` without a source.
#[track_caller]
pub(crate) fn corrupt(detail: &'static str) -> Error {
    client_cache_err!(Corrupt { detail }, "stored value is invalid")
}

/// Builds `Invalid` on `field`.
#[track_caller]
pub(crate) fn invalid(field: &'static str, message: &'static str) -> Error {
    client_cache_err!(Invalid { field }, message)
}

/// Builds `Conflict`.
#[track_caller]
pub(crate) fn conflict(message: &'static str) -> Error {
    client_cache_err!(Conflict, message)
}

/// Maps a failure of `open_sqlite`.
#[track_caller]
pub(crate) fn from_open(error: storage_base::Error) -> Error {
    use storage_base::ErrorKind as Open;
    let kind = match error.kind() {
        Open::Busy => ErrorKind::Busy,
        Open::Io => ErrorKind::Io,
        Open::Misconfigured => ErrorKind::Misconfigured,
        Open::NotFound => ErrorKind::NotFound,
        Open::SchemaMismatch => ErrorKind::SchemaMismatch,
        Open::Database => ErrorKind::Database,
    };
    translate::<storage_base::Error, Error>(error, kind, "cannot open the client database")
}

/// Translates an adapter failure for a port: `Conflict` and `Invalid` stay
/// semantic, everything else is an operational `Port` failure.
#[track_caller]
pub(crate) fn to_port(name: &'static str) -> impl FnOnce(Error) -> client_state::Error {
    move |error| match error.kind() {
        ErrorKind::Conflict => client_state::Error::port_conflict(name, error),
        ErrorKind::Invalid { field } => translate::<Error, client_state::Error>(
            error,
            client_state::ErrorKind::Invalid { field },
            "value is out of bounds for the client database",
        ),
        _ => client_state::Error::port(name, error),
    }
}

#[track_caller]
fn classify(error: sqlx::Error) -> Error {
    let code = sqlite_code(&error).map(|code| code & 0xff);
    match (&error, code) {
        (sqlx::Error::Io(_), _) => client_cache_err!(Io, "client database i/o failed", error),
        (sqlx::Error::PoolTimedOut, _) | (_, Some(SQLITE_BUSY | SQLITE_LOCKED)) => {
            client_cache_err!(Busy, "client database is busy", error)
        }
        (_, Some(SQLITE_CONSTRAINT)) => client_cache_err!(
            Corrupt {
                detail: "row violates a schema constraint"
            },
            "row violates a schema constraint",
            error
        ),
        _ => client_cache_err!(Database, "client database operation failed", error),
    }
}

fn sqlite_code(error: &sqlx::Error) -> Option<i32> {
    let sqlx::Error::Database(database) = error else {
        return None;
    };
    database.code()?.parse().ok()
}
