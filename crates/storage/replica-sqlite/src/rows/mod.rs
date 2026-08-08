use crate::{Error, ErrorKind};
use event_log::{EventHash, EventPayload, LogEvent};
use id_base::Id;
use time_base::Timestamp;

#[derive(Debug)]
pub(crate) struct ReplicaEventRow {
    pub sequence: i64,
    pub event_id: Vec<u8>,
    pub occurred_seconds: i64,
    pub occurred_nanos: i64,
    pub previous_hash: Option<Vec<u8>>,
    pub event_hash: Vec<u8>,
    pub kind: String,
    pub body: String,
}

pub(crate) fn row_to_event(session_id: Id, row: &ReplicaEventRow) -> Result<LogEvent, Error> {
    let sequence = row
        .sequence
        .try_into()
        .map_err(|_| replica_sqlite_err!(InvalidData, "event sequence is negative"))?;
    let event_id = id_from_bytes(&row.event_id)?;
    let occurred_at = timestamp_from_columns(row.occurred_seconds, row.occurred_nanos)?;
    let previous_hash = row
        .previous_hash
        .as_deref()
        .map(|bytes| EventHash::from_bytes(&bytes))
        .transpose()
        .map_err(event_log_error)?;
    let hash = EventHash::from_bytes(&row.event_hash).map_err(event_log_error)?;
    let payload =
        EventPayload::from_storage(&row.kind, row.body.clone()).map_err(event_log_error)?;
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
