use crate::{Error, ErrorKind};
use id_base::Id;
use time_base::Timestamp;

pub(crate) fn id_from_bytes(bytes: &[u8]) -> Result<Id, Error> {
    Id::from_slice(bytes)
        .map_err(|error| session_sqlite_err!(InvalidData, "identifier is not a UUID", error,))
}

pub(crate) fn timestamp_from_columns(seconds: i64, nanos: i64) -> Result<Timestamp, Error> {
    let nanos = u32::try_from(nanos)
        .map_err(|_| session_sqlite_err!(InvalidData, "timestamp nanoseconds are invalid"))?;
    Timestamp::from_unix_timestamp(seconds)
        .and_then(|timestamp| timestamp.replace_nanosecond(nanos))
        .map_err(|error| session_sqlite_err!(InvalidData, "timestamp is invalid", error,))
}
