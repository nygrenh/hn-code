//! Runtime-neutral synchronization state for validated replica events.
//!
//! [`SyncState`] is the admission gate for remote wire events. It validates
//! event hashes before cursor advancement and commits one event at a time. A
//! cancellation or storage failure in a higher layer may therefore leave a
//! durable prefix; callers reload before retrying an uncertain operation.
//!
//! ```
//! use id_base::SessionId;
//! use tau_sync::SyncState;
//!
//! let state = SyncState::new(SessionId::new());
//! assert_eq!(state.cursor().next_sequence, 1);
//! ```
#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use event_log::{EventHash, EventLog, EventPayload, LogEvent};
use id_base::{EventId, RequestId, SessionId};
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

/// A validated synchronization cursor and event-hash index.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SyncState {
    session_id: SessionId,
    cursor: Cursor,
    hashes: BTreeMap<u64, EventHash>,
}

impl SyncState {
    /// Creates a cursor at the beginning of a session.
    pub fn new(session_id: SessionId) -> Self {
        Self {
            session_id,
            cursor: Cursor::beginning(),
            hashes: BTreeMap::new(),
        }
    }

    /// Restores a cursor from hash-only metadata.
    ///
    /// This legacy form validates sequence continuity but cannot reconstruct
    /// event canonical hashes from metadata alone. Callers must validate the
    /// corresponding events separately; [`Self::from_history`] is the
    /// canonical restoration path.
    pub fn from_hash_history(
        session_id: SessionId,
        history: impl IntoIterator<Item = (u64, EventHash)>,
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
                last_hash: Some(hash.into()),
            };
        }
        Ok(state)
    }

    /// Builds a cursor from a complete, canonical event history. This verifies
    /// event hashes, session identity, sequence continuity, and lifecycle
    /// invariants before exposing the cursor.
    /// Restores a cursor from a complete, canonical event history.
    ///
    /// # Errors
    ///
    /// Returns a semantic event/sequence error and leaves no partially
    /// restored state visible to the caller.
    pub fn from_history(
        session_id: SessionId,
        history: impl IntoIterator<Item = LogEvent>,
    ) -> Result<Self, Error> {
        let events: Vec<LogEvent> = history.into_iter().collect();
        EventLog::from_events(session_id, events.clone())
            .map_err(|error| sync_err!(InvalidEvent, "sync history failed validation", error,))?;

        let mut state = Self::new(session_id);
        for event in events {
            state.hashes.insert(event.sequence(), event.hash());
            state.cursor = Cursor {
                next_sequence: event.sequence().checked_add(1).ok_or_else(|| {
                    sync_err!(SequenceOverflow, "sync cursor sequence overflowed")
                })?,
                last_hash: Some(event.hash().into()),
            };
        }
        Ok(state)
    }

    /// Compatibility spelling for [`Self::from_history`].
    pub fn from_event_history(
        session_id: SessionId,
        history: impl IntoIterator<Item = LogEvent>,
    ) -> Result<Self, Error> {
        Self::from_history(session_id, history)
    }

    /// Returns the session identifier.
    pub fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Returns the passive protocol cursor representation.
    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    /// Validates and admits one wire event.
    ///
    /// # Errors
    ///
    /// Returns a semantic error for a wrong session, invalid hash, duplicate
    /// conflict, sequence gap, previous-hash mismatch, or sequence overflow.
    /// The state is unchanged on error.
    pub fn ingest(&mut self, event: &WireEvent) -> Result<IngestDecision, Error> {
        let session_id = SessionId::from(event.session_id);
        if session_id != self.session_id {
            return Err(sync_err!(WrongSession, "event belongs to another session",));
        }

        // Sync is the semantic admission gate for remote events. The event
        // log can preserve opaque records already present in local storage,
        // but a client must not advance its durable cursor for an event it
        // cannot interpret.
        let _canonical = from_wire_event(event)?;
        let hash = EventHash::from(event.hash);
        let previous_hash = event.previous_hash.map(EventHash::from);
        if event.sequence < self.cursor.next_sequence {
            return match self.hashes.get(&event.sequence) {
                Some(existing) if existing == &hash => Ok(IngestDecision::Duplicate),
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
        if previous_hash.map(Into::into) != self.cursor.last_hash {
            return Err(sync_err!(
                PreviousHashMismatch,
                "event does not continue the local cursor",
            ));
        }

        let next_sequence = event
            .sequence
            .checked_add(1)
            .ok_or_else(|| sync_err!(SequenceOverflow, "sync cursor sequence overflowed"))?;
        self.hashes.insert(event.sequence, hash);
        self.cursor = Cursor {
            next_sequence,
            last_hash: Some(hash.into()),
        };
        Ok(IngestDecision::Applied)
    }

    /// Builds a passive protocol resume request.
    pub fn resume(&self, request_id: RequestId) -> protocol::ResumeRequest {
        protocol::ResumeRequest {
            request_id: request_id.into(),
            session_id: self.session_id.into(),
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
        SessionId::from(event.session_id),
        event.sequence,
        EventId::from(event.event_id),
        occurred_at,
        previous_hash,
        hash,
        payload,
    )
    .map_err(|error| sync_err!(InvalidEvent, "wire event hash is invalid", error,))?;
    Ok(log_event)
}

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests {
    use super::*;
    use event_log::EventPayload;
    use protocol::{WireEventPayload, WireTimestamp};

    fn history() -> (SessionId, Vec<LogEvent>) {
        let session_id = SessionId::new();
        let mut log = EventLog::new(session_id);
        log.append(
            EventId::new(),
            time_base::Timestamp::from_unix_timestamp(1).unwrap(),
            EventPayload::SessionStarted,
        )
        .unwrap();
        log.append(
            EventId::new(),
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
            session_id: event.session_id().into(),
            sequence: event.sequence(),
            event_id: event.event_id().into(),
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

    fn first_two(events: &[LogEvent]) -> (&LogEvent, &LogEvent) {
        (
            events.first().expect("history has a first event"),
            events.get(1).expect("history has a second event"),
        )
    }

    #[test]
    fn resumes_in_order_and_replays_idempotently() {
        let (session_id, events) = history();
        let (first_event, second_event) = first_two(&events);
        let first = wire(first_event);
        let second = wire(second_event);
        let mut state = SyncState::new(session_id);
        assert_eq!(state.ingest(&first).unwrap(), IngestDecision::Applied);
        assert_eq!(state.ingest(&first).unwrap(), IngestDecision::Duplicate);
        assert_eq!(state.ingest(&second).unwrap(), IngestDecision::Applied);
        assert_eq!(state.cursor().next_sequence, 3);
    }

    #[test]
    fn rejects_sequence_gaps() {
        let (session_id, events) = history();
        let (_, second_event) = first_two(&events);
        let mut state = SyncState::new(session_id);
        let error = state.ingest(&wire(second_event)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::OutOfOrder);
    }

    #[test]
    fn validates_history_hashes_before_building_cursor() {
        let (_session_id, events) = history();
        let (_, second_event) = first_two(&events);
        let error = LogEvent::from_storage(
            second_event.session_id(),
            second_event.sequence(),
            second_event.event_id(),
            second_event.occurred_at(),
            second_event.previous_hash(),
            second_event.hash(),
            EventPayload::Message {
                content: "tampered".into(),
            },
        )
        .unwrap_err();
        assert_eq!(error.kind(), event_log::ErrorKind::HashBreak);
    }

    #[test]
    fn rejects_hash_mismatch_before_duplicate_classification() {
        let (session_id, events) = history();
        let (first_event, _) = first_two(&events);
        let first = wire(first_event);
        let mut altered = wire(first_event);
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
        let (first_event, second_event) = first_two(&events);
        let mut state = SyncState::new(session_id);
        state.ingest(&wire(first_event)).unwrap();

        let mut unknown = wire(second_event);
        unknown.payload = WireEventPayload::Unknown {
            event_type: "FutureEvent".into(),
            data: r#"{"value":1}"#.into(),
        };

        let error = state.ingest(&unknown).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidEvent);
        assert_eq!(state.cursor().next_sequence, 2);
        assert_eq!(
            state.cursor().last_hash,
            Some(*first_event.hash().as_bytes())
        );
    }

    #[test]
    fn rejects_cursor_sequence_overflow() {
        let (session_id, events) = history();
        let (first_event, _) = first_two(&events);
        let previous_hash = EventHash::from([7; 32]);
        let event = LogEvent::new(
            session_id,
            u64::MAX,
            EventId::new(),
            first_event.occurred_at(),
            Some(previous_hash),
            EventPayload::Message {
                content: "last".into(),
            },
        )
        .unwrap();
        let mut state = SyncState {
            session_id,
            cursor: Cursor {
                next_sequence: u64::MAX,
                last_hash: Some(previous_hash.into()),
            },
            hashes: BTreeMap::new(),
        };
        let error = state.ingest(&wire(&event)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::SequenceOverflow);
    }
}
