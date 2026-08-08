use crate::{Error, ErrorKind};
use event_log::{EventHash, EventPayload, LogEvent};
use id_base::Id;
use storage_base::{prelude::Row, sqlx};
use time_base::Timestamp;

pub(crate) fn row_to_event(
    session_id: Id,
    row: &sqlx::sqlite::SqliteRow,
) -> Result<LogEvent, Error> {
    let sequence = row
        .try_get::<i64, _>("sequence")
        .map_err(database_error)?
        .try_into()
        .map_err(|_| replica_sqlite_err!(InvalidData, "event sequence is negative"))?;
    let event_id = id_from_bytes(
        &row.try_get::<Vec<u8>, _>("event_id")
            .map_err(database_error)?,
    )?;
    let occurred_at = timestamp_from_columns(
        row.try_get("occurred_seconds").map_err(database_error)?,
        row.try_get("occurred_nanos").map_err(database_error)?,
    )?;
    let previous_hash = row
        .try_get::<Option<Vec<u8>>, _>("previous_hash")
        .map_err(database_error)?
        .map(|bytes| EventHash::from_bytes(&bytes))
        .transpose()
        .map_err(event_log_error)?;
    let hash = EventHash::from_bytes(
        &row.try_get::<Vec<u8>, _>("event_hash")
            .map_err(database_error)?,
    )
    .map_err(event_log_error)?;
    let payload = EventPayload::from_storage(
        &row.try_get::<String, _>("kind").map_err(database_error)?,
        row.try_get("body").map_err(database_error)?,
    )
    .map_err(event_log_error)?;
    Ok(LogEvent::from_storage(
        session_id,
        sequence,
        event_id,
        occurred_at,
        previous_hash,
        hash,
        payload,
    ))
}

pub(crate) fn id_from_bytes(bytes: &[u8]) -> Result<Id, Error> {
    Id::from_slice(bytes)
        .map_err(|error| replica_sqlite_err!(InvalidData, "identifier is not a UUID", error,))
}

pub(crate) fn timestamp_from_columns(seconds: i64, nanos: i64) -> Result<Timestamp, Error> {
    let nanos = u32::try_from(nanos)
        .map_err(|_| replica_sqlite_err!(InvalidData, "timestamp nanoseconds are invalid"))?;
    Timestamp::from_unix_timestamp(seconds)
        .and_then(|timestamp| timestamp.replace_nanosecond(nanos))
        .map_err(|error| replica_sqlite_err!(InvalidData, "timestamp is invalid", error,))
}

pub(crate) fn database_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    replica_sqlite_err!(Database, "SQLite operation failed", error,)
}

pub(crate) fn event_log_error(error: event_log::Error) -> Error {
    replica_sqlite_err!(InvalidData, "event log data is invalid", error,)
}

pub(crate) fn ensure_session_id(stored: Id, requested: Id) -> Result<(), Error> {
    if stored != requested {
        return Err(replica_sqlite_err!(
            Conflict,
            "requested replica session does not belong to this database",
        ));
    }
    Ok(())
}
