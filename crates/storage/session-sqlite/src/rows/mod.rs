#![expect(
    unused_imports,
    reason = "row conversions are selected by enabled database features"
)]
use crate::prelude::*;

use crate::{Error, ErrorKind};
use event_log::{EventHash, EventPayload, LogEvent};
use id_base::{EventId, Id, ProjectId, SessionId};
use session::{SessionStatus, SessionSummary};
use time_base::Timestamp;

#[derive(Debug)]
pub(crate) struct SessionSummaryRow {
    pub session_id: Vec<u8>,
    pub project_id: Vec<u8>,
    pub created_seconds: i64,
    pub created_nanos: i64,
    pub status: String,
}

pub(crate) fn row_to_session_summary(row: SessionSummaryRow) -> Result<SessionSummary, Error> {
    let session_id = session_id_from_bytes(&row.session_id)?;
    let project_id = project_id_from_bytes(&row.project_id)?;
    let created_at = timestamp_from_columns(row.created_seconds, row.created_nanos)?;
    let status = row.status.parse::<SessionStatus>().map_err(|error| {
        session_sqlite_err!(InvalidData, "persisted session status is invalid", error,)
    })?;
    Ok(SessionSummary::new(
        session_id, project_id, created_at, status,
    ))
}

#[derive(Debug)]
pub(crate) struct SessionEventRow {
    pub sequence: i64,
    pub event_id: Vec<u8>,
    pub occurred_seconds: i64,
    pub occurred_nanos: i64,
    pub previous_hash: Option<Vec<u8>>,
    pub event_hash: Vec<u8>,
    pub kind: String,
    pub body: String,
}

pub(crate) fn row_to_event(session_id: SessionId, row: SessionEventRow) -> Result<LogEvent, Error> {
    let sequence = row
        .sequence
        .try_into()
        .map_err(|error| session_sqlite_err!(InvalidData, "event sequence is negative", error,))?;
    let event_id = event_id_from_bytes(&row.event_id)?;
    let occurred_at = timestamp_from_columns(row.occurred_seconds, row.occurred_nanos)?;
    let previous_hash = row
        .previous_hash
        .as_deref()
        .map(EventHash::from_bytes)
        .transpose()
        .map_err(event_log_error)?;
    let hash = EventHash::from_bytes(&row.event_hash).map_err(event_log_error)?;
    let payload = EventPayload::from_storage(&row.kind, row.body).map_err(event_log_error)?;
    LogEvent::from_storage(
        session_id,
        sequence,
        event_id,
        occurred_at,
        previous_hash,
        hash,
        payload,
    )
    .map_err(event_log_error)
}

pub(crate) fn id_from_bytes(bytes: &[u8]) -> Result<Id, Error> {
    Id::from_slice(bytes)
        .map_err(|error| session_sqlite_err!(InvalidData, "identifier is not a UUID", error,))
}

pub(crate) fn event_id_from_bytes(bytes: &[u8]) -> Result<EventId, Error> {
    id_from_bytes(bytes).map(EventId::from_uuid)
}

pub(crate) fn project_id_from_bytes(bytes: &[u8]) -> Result<ProjectId, Error> {
    id_from_bytes(bytes).map(ProjectId::from_uuid)
}

pub(crate) fn session_id_from_bytes(bytes: &[u8]) -> Result<SessionId, Error> {
    id_from_bytes(bytes).map(SessionId::from_uuid)
}

pub(crate) fn timestamp_from_columns(seconds: i64, nanos: i64) -> Result<Timestamp, Error> {
    let nanos = u32::try_from(nanos).map_err(|error| {
        session_sqlite_err!(InvalidData, "timestamp nanoseconds are invalid", error,)
    })?;
    Timestamp::from_unix_timestamp(seconds)
        .and_then(|timestamp| timestamp.replace_nanosecond(nanos))
        .map_err(|error| session_sqlite_err!(InvalidData, "timestamp is invalid", error,))
}

pub(crate) fn event_log_error(error: event_log::Error) -> Error {
    session_sqlite_err!(InvalidData, "event log data is invalid", error,)
}
