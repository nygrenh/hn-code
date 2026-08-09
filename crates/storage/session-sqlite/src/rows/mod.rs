#![expect(
    unused_imports,
    reason = "row conversions are selected by enabled database features"
)]
use crate::prelude::*;

use crate::{Error, ErrorKind};
use id_base::{EventId, Id, ProjectId, SessionId};
use time_base::Timestamp;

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
