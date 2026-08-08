use crate::{Error, ErrorKind};
use event_log::{EventHash, EventPayload, LogEvent};
use protocol::{WireEvent, WireEventPayload};

pub fn from_wire_event(event: &WireEvent) -> Result<LogEvent, Error> {
    let payload = match &event.payload {
        WireEventPayload::SessionStarted => EventPayload::SessionStarted,
        WireEventPayload::Message { content } => EventPayload::Message {
            content: content.clone(),
        },
        WireEventPayload::Checkpoint { label } => EventPayload::Checkpoint {
            label: label.clone(),
        },
        WireEventPayload::SessionCompleted => EventPayload::SessionCompleted,
        WireEventPayload::Unknown { event_type, data } => EventPayload::Unknown {
            event_type: event_type.clone(),
            data: data.clone(),
        },
    };
    let occurred_at = event
        .occurred_at
        .to_timestamp()
        .map_err(|error| replica_err!(InvalidEvent, "wire event timestamp is invalid", error,))?;
    let previous_hash = event
        .previous_hash
        .map(|bytes| EventHash::from_bytes(&bytes))
        .transpose()
        .map_err(event_error)?;
    let hash = EventHash::from_bytes(&event.hash).map_err(event_error)?;
    Ok(LogEvent::from_storage(
        event.session_id,
        event.sequence,
        event.event_id,
        occurred_at,
        previous_hash,
        hash,
        payload,
    ))
}

pub fn to_wire_event(event: &LogEvent) -> WireEvent {
    let payload = match event.payload() {
        EventPayload::SessionStarted => WireEventPayload::SessionStarted,
        EventPayload::Message { content } => WireEventPayload::Message {
            content: content.clone(),
        },
        EventPayload::Checkpoint { label } => WireEventPayload::Checkpoint {
            label: label.clone(),
        },
        EventPayload::SessionCompleted => WireEventPayload::SessionCompleted,
        EventPayload::Unknown { event_type, data } => WireEventPayload::Unknown {
            event_type: event_type.clone(),
            data: data.clone(),
        },
    };
    WireEvent {
        session_id: event.session_id(),
        sequence: event.sequence(),
        event_id: event.event_id(),
        occurred_at: protocol::WireTimestamp::from_timestamp(event.occurred_at()),
        previous_hash: event.previous_hash().map(|hash| *hash.as_bytes()),
        hash: *event.hash().as_bytes(),
        payload,
    }
}

fn event_error(error: event_log::Error) -> Error {
    replica_err!(InvalidEvent, "replica event failed validation", error,)
}
