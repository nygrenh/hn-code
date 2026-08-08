#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use event_log::{EventHash, EventLog, EventPayload, LogEvent};
use id_base::Id;
use protocol::{Cursor, WireEvent};

error_base::define_error!(
    Error,
    ErrorKind,
    sync_err {
        WrongSession,
        OutOfOrder,
        PreviousHashMismatch,
        ConflictingDuplicate,
        InvalidEvent,
        SequenceOverflow
    }
);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IngestDecision {
    Applied,
    Duplicate,
}

#[derive(Clone, Debug)]
pub struct SyncState {
    session_id: Id,
    cursor: Cursor,
    hashes: BTreeMap<u64, [u8; 32]>,
}

impl SyncState {
    pub fn new(session_id: Id) -> Self {
        Self {
            session_id,
            cursor: Cursor::beginning(),
            hashes: BTreeMap::new(),
        }
    }

    /// Restores a cursor from hash-only metadata. Callers using this legacy
    /// form must have validated the corresponding events separately.
    pub fn from_hash_history(
        session_id: Id,
        history: impl IntoIterator<Item = (u64, [u8; 32])>,
    ) -> Result<Self, Error> {
        let mut state = Self::new(session_id);
        for (sequence, hash) in history {
            if sequence != state.cursor.next_sequence {
                return Err(sync_err!(OutOfOrder, "replica history is not contiguous",));
            }
            state.hashes.insert(sequence, hash);
            state.cursor = Cursor {
                next_sequence: sequence.checked_add(1).ok_or_else(|| {
                    sync_err!(SequenceOverflow, "sync cursor sequence overflowed")
                })?,
                last_hash: Some(hash),
            };
        }
        Ok(state)
    }

    /// Builds a cursor from a complete, canonical event history. This verifies
    /// event hashes, session identity, sequence continuity, and lifecycle
    /// invariants before exposing the cursor.
    pub fn from_history(
        session_id: Id,
        history: impl IntoIterator<Item = LogEvent>,
    ) -> Result<Self, Error> {
        let events: Vec<LogEvent> = history.into_iter().collect();
        EventLog::from_events(session_id, events.clone())
            .map_err(|error| sync_err!(InvalidEvent, "sync history failed validation", error,))?;

        let mut state = Self::new(session_id);
        for event in events {
            state
                .hashes
                .insert(event.sequence(), *event.hash().as_bytes());
            state.cursor = Cursor {
                next_sequence: event.sequence().checked_add(1).ok_or_else(|| {
                    sync_err!(SequenceOverflow, "sync cursor sequence overflowed")
                })?,
                last_hash: Some(*event.hash().as_bytes()),
            };
        }
        Ok(state)
    }

    pub fn from_event_history(
        session_id: Id,
        history: impl IntoIterator<Item = LogEvent>,
    ) -> Result<Self, Error> {
        Self::from_history(session_id, history)
    }

    pub fn session_id(&self) -> Id {
        self.session_id
    }

    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    pub fn ingest(&mut self, event: &WireEvent) -> Result<IngestDecision, Error> {
        if event.session_id != self.session_id {
            return Err(sync_err!(WrongSession, "event belongs to another session",));
        }

        // Sync is the semantic admission gate for remote events. The event
        // log can preserve opaque records already present in local storage,
        // but a client must not advance its durable cursor for an event it
        // cannot interpret.
        let _canonical = from_wire_event(event)?;
        if event.sequence < self.cursor.next_sequence {
            return match self.hashes.get(&event.sequence) {
                Some(hash) if hash == &event.hash => Ok(IngestDecision::Duplicate),
                _ => Err(sync_err!(
                    ConflictingDuplicate,
                    "received a conflicting event for an already applied sequence",
                )),
            };
        }
        if event.sequence > self.cursor.next_sequence {
            return Err(sync_err!(
                OutOfOrder,
                "received an event with a sequence gap",
            ));
        }
        if event.previous_hash != self.cursor.last_hash {
            return Err(sync_err!(
                PreviousHashMismatch,
                "event does not continue the local cursor",
            ));
        }

        let next_sequence = event
            .sequence
            .checked_add(1)
            .ok_or_else(|| sync_err!(SequenceOverflow, "sync cursor sequence overflowed"))?;
        self.hashes.insert(event.sequence, event.hash);
        self.cursor = Cursor {
            next_sequence,
            last_hash: Some(event.hash),
        };
        Ok(IngestDecision::Applied)
    }

    pub fn resume(&self, request_id: Id) -> protocol::ResumeRequest {
        protocol::ResumeRequest {
            request_id,
            session_id: self.session_id,
            cursor: self.cursor,
        }
    }
}

fn from_wire_event(event: &WireEvent) -> Result<LogEvent, Error> {
    let payload = match &event.payload {
        protocol::WireEventPayload::SessionStarted => EventPayload::SessionStarted,
        protocol::WireEventPayload::Message { content } => EventPayload::Message {
            content: content.clone(),
        },
        protocol::WireEventPayload::Checkpoint { label } => EventPayload::Checkpoint {
            label: label.clone(),
        },
        protocol::WireEventPayload::SessionCompleted => EventPayload::SessionCompleted,
        protocol::WireEventPayload::Unknown { event_type, .. } => {
            return Err(sync_err!(
                InvalidEvent,
                format!("unsupported wire event payload: {event_type}"),
            ));
        }
    };
    let occurred_at = event
        .occurred_at
        .to_timestamp()
        .map_err(|error| sync_err!(InvalidEvent, "wire event timestamp is invalid", error,))?;
    let previous_hash = event
        .previous_hash
        .map(|bytes| EventHash::from_bytes(&bytes))
        .transpose()
        .map_err(|error| sync_err!(InvalidEvent, "wire event previous hash is invalid", error,))?;
    let hash = EventHash::from_bytes(&event.hash)
        .map_err(|error| sync_err!(InvalidEvent, "wire event hash is invalid", error,))?;
    let log_event = LogEvent::from_storage(
        event.session_id,
        event.sequence,
        event.event_id,
        occurred_at,
        previous_hash,
        hash,
        payload,
    );
    log_event
        .verify()
        .map_err(|error| sync_err!(InvalidEvent, "wire event hash is invalid", error,))?;
    Ok(log_event)
}

pub mod prelude {
    pub use crate::{Error, ErrorKind, IngestDecision, SyncState};
}

pub mod re_exports {
    pub use protocol::{Cursor, WireEvent};
}

#[cfg(test)]
mod tests {
    use super::*;
    use event_log::EventPayload;
    use protocol::{WireEventPayload, WireTimestamp};

    fn history() -> (Id, Vec<LogEvent>) {
        let session_id = Id::new_v4();
        let mut log = EventLog::new(session_id);
        log.append(
            Id::new_v4(),
            time_base::Timestamp::from_unix_timestamp(1).unwrap(),
            EventPayload::SessionStarted,
        )
        .unwrap();
        log.append(
            Id::new_v4(),
            time_base::Timestamp::from_unix_timestamp(2).unwrap(),
            EventPayload::Message {
                content: "hello".into(),
            },
        )
        .unwrap();
        (session_id, log.events().to_vec())
    }

    fn wire(event: &LogEvent) -> WireEvent {
        WireEvent {
            session_id: event.session_id(),
            sequence: event.sequence(),
            event_id: event.event_id(),
            occurred_at: WireTimestamp::from_timestamp(event.occurred_at()),
            previous_hash: event.previous_hash().map(|hash| *hash.as_bytes()),
            hash: *event.hash().as_bytes(),
            payload: match event.payload() {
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
            },
        }
    }

    #[test]
    fn resumes_in_order_and_replays_idempotently() {
        let (session_id, events) = history();
        let first = wire(&events[0]);
        let second = wire(&events[1]);
        let mut state = SyncState::new(session_id);
        assert_eq!(state.ingest(&first).unwrap(), IngestDecision::Applied);
        assert_eq!(state.ingest(&first).unwrap(), IngestDecision::Duplicate);
        assert_eq!(state.ingest(&second).unwrap(), IngestDecision::Applied);
        assert_eq!(state.cursor().next_sequence, 3);
    }

    #[test]
    fn rejects_sequence_gaps() {
        let (session_id, events) = history();
        let mut state = SyncState::new(session_id);
        let error = state.ingest(&wire(&events[1])).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::OutOfOrder);
    }

    #[test]
    fn validates_history_hashes_before_building_cursor() {
        let (session_id, mut events) = history();
        events[1] = LogEvent::from_storage(
            events[1].session_id(),
            events[1].sequence(),
            events[1].event_id(),
            events[1].occurred_at(),
            events[1].previous_hash(),
            events[1].hash(),
            EventPayload::Message {
                content: "tampered".into(),
            },
        );
        let error = SyncState::from_history(session_id, events).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidEvent);
    }

    #[test]
    fn rejects_hash_mismatch_before_duplicate_classification() {
        let (session_id, events) = history();
        let first = wire(&events[0]);
        let mut altered = wire(&events[0]);
        altered.payload = WireEventPayload::Message {
            content: "not the start event".into(),
        };
        let mut state = SyncState::new(session_id);
        state.ingest(&first).unwrap();
        let error = state.ingest(&altered).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidEvent);
    }

    #[test]
    fn rejects_unknown_wire_events_without_advancing_cursor() {
        let (session_id, events) = history();
        let mut state = SyncState::new(session_id);
        state.ingest(&wire(&events[0])).unwrap();

        let mut unknown = wire(&events[1]);
        unknown.payload = WireEventPayload::Unknown {
            event_type: "FutureEvent".into(),
            data: r#"{"value":1}"#.into(),
        };

        let error = state.ingest(&unknown).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidEvent);
        assert_eq!(state.cursor().next_sequence, 2);
        assert_eq!(state.cursor().last_hash, Some(*events[0].hash().as_bytes()));
    }

    #[test]
    fn rejects_cursor_sequence_overflow() {
        let (session_id, events) = history();
        let previous_hash = [7; 32];
        let mut event = LogEvent::from_storage(
            session_id,
            u64::MAX,
            Id::new_v4(),
            events[0].occurred_at(),
            Some(EventHash::from_bytes(&previous_hash).unwrap()),
            EventHash::ZERO,
            EventPayload::Message {
                content: "last".into(),
            },
        );
        event = LogEvent::from_storage(
            event.session_id(),
            event.sequence(),
            event.event_id(),
            event.occurred_at(),
            event.previous_hash(),
            event.canonical_hash(),
            event.payload().clone(),
        );
        let mut state = SyncState {
            session_id,
            cursor: Cursor {
                next_sequence: u64::MAX,
                last_hash: Some(previous_hash),
            },
            hashes: BTreeMap::new(),
        };
        let error = state.ingest(&wire(&event)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::SequenceOverflow);
    }
}
