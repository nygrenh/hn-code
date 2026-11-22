//! Error constructors shared by the ports and conversions.
use crate::prelude::*;

/// Maps a wire timestamp to the view type, naming the offending field.
pub(crate) fn timestamp(
    field: &'static str,
    millis: protocol::UnixMillis,
) -> Result<time_base::Timestamp, Error> {
    time_base::Timestamp::from_unix_millis(millis.0)
        .map_err(|error| client_state_err!(Invalid { field }, "timestamp is out of range", error))
}

impl Error {
    /// An adapter's failure behind a port, keeping its source.
    pub fn port<E>(name: &'static str, source: E) -> Self
    where
        E: std::error::Error + Send + Sync + 'static,
    {
        client_state_err!(Port { name }, "client port failed", source)
    }

    /// An adapter's semantic refusal behind a port: the request conflicts with
    /// stored state (lost ownership, revoked master, diverging record). Not retried.
    pub fn port_conflict<E>(name: &'static str, source: E) -> Self
    where
        E: std::error::Error + Send + Sync + 'static,
    {
        client_state_err!(
            PortConflict { name },
            "client port refused the change",
            source
        )
    }
}
