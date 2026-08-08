#![forbid(unsafe_code)]

use id_base::Id;
use integrity_base::{
    Digest,
    sha2::{Digest as Sha2Digest, Sha256},
};
use time_base::Timestamp;

error_base::define_error!(
    Error,
    ErrorKind,
    event_log_err {
        InvalidEvent,
        InvalidLifecycle,
        SequenceBreak,
        HashBreak,
        InvalidPayload,
        SequenceOverflow
    }
);

const CANONICAL_DOMAIN: &[u8] = b"tau:event-log:v1";

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct EventHash(Digest);

impl EventHash {
    pub const ZERO: Self = Self([0; 32]);

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        let bytes: Digest = bytes
            .try_into()
            .map_err(|_| event_log_err!(InvalidEvent, "event hash must contain 32 bytes"))?;
        Ok(Self(bytes))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EventPayload {
    SessionStarted,
    Message { content: String },
    Checkpoint { label: String },
    SessionCompleted,
}

impl EventPayload {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::SessionStarted => "session_started",
            Self::Message { .. } => "message",
            Self::Checkpoint { .. } => "checkpoint",
            Self::SessionCompleted => "session_completed",
        }
    }

    pub fn body(&self) -> &str {
        match self {
            Self::SessionStarted | Self::SessionCompleted => "",
            Self::Message { content } | Self::Checkpoint { label: content } => content,
        }
    }

    pub fn from_storage(kind: &str, body: String) -> Result<Self, Error> {
        match kind {
            "session_started" if body.is_empty() => Ok(Self::SessionStarted),
            "message" => Ok(Self::Message { content: body }),
            "checkpoint" => Ok(Self::Checkpoint { label: body }),
            "session_completed" if body.is_empty() => Ok(Self::SessionCompleted),
            _ => Err(event_log_err!(
                InvalidPayload,
                format!("unknown or malformed event payload: {kind}"),
            )),
        }
    }

    fn encode_canonical(&self, output: &mut Vec<u8>) {
        put_bytes(output, self.kind().as_bytes());
        put_bytes(output, self.body().as_bytes());
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LogEvent {
    session_id: Id,
    sequence: u64,
    event_id: Id,
    occurred_at: Timestamp,
    previous_hash: Option<EventHash>,
    hash: EventHash,
    payload: EventPayload,
}

impl LogEvent {
    pub fn session_id(&self) -> Id {
        self.session_id
    }

    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    pub fn event_id(&self) -> Id {
        self.event_id
    }

    pub fn occurred_at(&self) -> Timestamp {
        self.occurred_at
    }

    pub fn previous_hash(&self) -> Option<EventHash> {
        self.previous_hash
    }

    pub fn hash(&self) -> EventHash {
        self.hash
    }

    pub fn payload(&self) -> &EventPayload {
        &self.payload
    }

    pub fn verify(&self) -> Result<(), Error> {
        if self.hash != self.canonical_hash() {
            return Err(event_log_err!(
                HashBreak,
                format!("event {} has an invalid hash", self.sequence),
            ));
        }
        Ok(())
    }

    pub fn canonical_hash(&self) -> EventHash {
        EventHash(hash_bytes(&self.canonical_bytes()))
    }

    fn canonical_bytes(&self) -> Vec<u8> {
        let mut output = Vec::with_capacity(128);
        put_bytes(&mut output, CANONICAL_DOMAIN);
        output.extend_from_slice(self.session_id.as_bytes());
        output.extend_from_slice(&self.sequence.to_le_bytes());
        output.extend_from_slice(self.event_id.as_bytes());
        output.extend_from_slice(&self.occurred_at.unix_timestamp().to_le_bytes());
        output.extend_from_slice(&self.occurred_at.nanosecond().to_le_bytes());
        match self.previous_hash {
            Some(hash) => {
                output.push(1);
                output.extend_from_slice(hash.as_bytes());
            }
            None => output.push(0),
        }
        self.payload.encode_canonical(&mut output);
        output
    }

    pub fn from_storage(
        session_id: Id,
        sequence: u64,
        event_id: Id,
        occurred_at: Timestamp,
        previous_hash: Option<EventHash>,
        hash: EventHash,
        payload: EventPayload,
    ) -> Self {
        Self {
            session_id,
            sequence,
            event_id,
            occurred_at,
            previous_hash,
            hash,
            payload,
        }
    }
}

#[derive(Clone, Debug)]
pub struct EventLog {
    session_id: Id,
    events: Vec<LogEvent>,
}

impl EventLog {
    pub fn new(session_id: Id) -> Self {
        Self {
            session_id,
            events: Vec::new(),
        }
    }

    pub fn from_events(session_id: Id, events: Vec<LogEvent>) -> Result<Self, Error> {
        let log = Self { session_id, events };
        log.validate()?;
        Ok(log)
    }

    pub fn session_id(&self) -> Id {
        self.session_id
    }

    pub fn events(&self) -> &[LogEvent] {
        &self.events
    }

    pub fn last_hash(&self) -> Option<EventHash> {
        self.events.last().map(LogEvent::hash)
    }

    pub fn append(
        &mut self,
        event_id: Id,
        occurred_at: Timestamp,
        payload: EventPayload,
    ) -> Result<LogEvent, Error> {
        let sequence = u64::try_from(self.events.len())
            .ok()
            .and_then(|length| length.checked_add(1))
            .ok_or_else(|| event_log_err!(SequenceOverflow, "event sequence overflowed"))?;
        let event = LogEvent {
            session_id: self.session_id,
            sequence,
            event_id,
            occurred_at,
            previous_hash: self.last_hash(),
            hash: EventHash::ZERO,
            payload,
        };
        let event = LogEvent {
            hash: event.canonical_hash(),
            ..event
        };
        let mut events = self.events.clone();
        events.push(event.clone());
        Self::from_events(self.session_id, events)?;
        self.events.push(event.clone());
        Ok(event)
    }

    /// Appends an event received from another replica after validating the
    /// complete chain. Returns `false` when the exact event is already present.
    pub fn append_verified(&mut self, event: LogEvent) -> Result<bool, Error> {
        event.verify()?;
        if event.session_id != self.session_id {
            return Err(event_log_err!(
                SequenceBreak,
                "event belongs to another session",
            ));
        }
        if event.sequence == 0 {
            return Err(event_log_err!(
                SequenceBreak,
                "event sequence must be positive"
            ));
        }
        if let Ok(sequence) = usize::try_from(event.sequence)
            && sequence <= self.events.len()
        {
            let existing = self
                .events
                .get(sequence - 1)
                .ok_or_else(|| event_log_err!(SequenceBreak, "event sequence is invalid"))?;
            if existing == &event {
                return Ok(false);
            }
            return Err(event_log_err!(
                SequenceBreak,
                format!("event {} conflicts with the local log", event.sequence),
            ));
        }

        let mut events = self.events.clone();
        events.push(event);
        let validated = Self::from_events(self.session_id, events)?;
        self.events = validated.events;
        Ok(true)
    }

    pub fn validate(&self) -> Result<(), Error> {
        if self.events.is_empty() {
            return Err(event_log_err!(
                InvalidLifecycle,
                "a session log must begin with session-started",
            ));
        }
        let mut previous_hash = None;
        let mut completed = false;
        for (index, event) in self.events.iter().enumerate() {
            let expected_sequence = index as u64 + 1;
            if event.session_id != self.session_id || event.sequence != expected_sequence {
                return Err(event_log_err!(
                    SequenceBreak,
                    format!("event sequence breaks at {expected_sequence}"),
                ));
            }
            if event.previous_hash != previous_hash {
                return Err(event_log_err!(
                    HashBreak,
                    format!("event {} points at the wrong previous hash", event.sequence),
                ));
            }
            event.verify()?;
            match event.payload() {
                EventPayload::SessionStarted if expected_sequence != 1 => {
                    return Err(event_log_err!(
                        InvalidLifecycle,
                        "session-started must be the first event",
                    ));
                }
                EventPayload::SessionStarted if index == 0 => {}
                EventPayload::SessionStarted => {
                    return Err(event_log_err!(
                        InvalidLifecycle,
                        "a session can only be started once",
                    ));
                }
                EventPayload::SessionCompleted if completed => {
                    return Err(event_log_err!(
                        InvalidLifecycle,
                        "a session can only be completed once",
                    ));
                }
                _ if index == 0 => {
                    return Err(event_log_err!(
                        InvalidLifecycle,
                        "a session log must begin with session-started",
                    ));
                }
                _ if completed => {
                    return Err(event_log_err!(
                        InvalidLifecycle,
                        "event follows session completion",
                    ));
                }
                EventPayload::SessionCompleted => completed = true,
                _ => {}
            }
            previous_hash = Some(event.hash);
        }
        Ok(())
    }
}

fn put_bytes(output: &mut Vec<u8>, bytes: &[u8]) {
    output.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    output.extend_from_slice(bytes);
}

fn hash_bytes(bytes: &[u8]) -> Digest {
    Sha256::digest(bytes).into()
}

pub mod prelude {
    pub use crate::{Error, ErrorKind, EventHash, EventLog, EventPayload, LogEvent};
}

pub mod re_exports {
    pub use id_base::Id;
    pub use time_base::Timestamp;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timestamp() -> Timestamp {
        Timestamp::from_unix_timestamp(1).unwrap()
    }

    #[test]
    fn appends_and_validates_hash_chain() {
        let session_id = Id::new_v4();
        let mut log = EventLog::new(session_id);
        let first = log
            .append(Id::new_v4(), timestamp(), EventPayload::SessionStarted)
            .unwrap();
        let second = log
            .append(
                Id::new_v4(),
                timestamp(),
                EventPayload::Message {
                    content: "hello".into(),
                },
            )
            .unwrap();

        assert_eq!(first.sequence(), 1);
        assert_eq!(second.sequence(), 2);
        assert_eq!(second.previous_hash(), Some(first.hash()));
        log.validate().unwrap();
    }

    #[test]
    fn detects_hash_breaks() {
        let session_id = Id::new_v4();
        let mut log = EventLog::new(session_id);
        log.append(Id::new_v4(), timestamp(), EventPayload::SessionStarted)
            .unwrap();
        let mut events = log.events.clone();
        events[0].payload = EventPayload::Message {
            content: "tampered".into(),
        };

        let error = EventLog::from_events(session_id, events).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::HashBreak);
    }

    #[test]
    fn canonical_hash_is_session_bound() {
        let session_id =
            Id::from_slice(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]).unwrap();
        let event_id = Id::from_slice(&[
            16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31,
        ])
        .unwrap();
        let mut log = EventLog::new(session_id);
        let event = log
            .append(
                event_id,
                Timestamp::from_unix_timestamp(42)
                    .unwrap()
                    .replace_nanosecond(7)
                    .unwrap(),
                EventPayload::SessionStarted,
            )
            .unwrap();

        assert_eq!(
            event.hash().as_bytes(),
            &[
                142, 238, 195, 73, 252, 46, 162, 116, 91, 20, 40, 112, 11, 143, 137, 96, 98, 194,
                118, 238, 19, 218, 221, 79, 42, 128, 90, 181, 144, 79, 195, 123,
            ]
        );

        let other_session = Id::from_slice(&[32; 16]).unwrap();
        let copied = LogEvent::from_storage(
            other_session,
            event.sequence(),
            event.event_id(),
            event.occurred_at(),
            event.previous_hash(),
            event.hash(),
            event.payload().clone(),
        );
        assert_eq!(copied.verify().unwrap_err().kind(), ErrorKind::HashBreak);
    }

    #[test]
    fn rejects_invalid_lifecycle_history() {
        let session_id = Id::new_v4();
        let mut log = EventLog::new(session_id);
        let started = log
            .append(Id::new_v4(), timestamp(), EventPayload::SessionStarted)
            .unwrap();
        let completed = log
            .append(Id::new_v4(), timestamp(), EventPayload::SessionCompleted)
            .unwrap();
        let mut duplicate = LogEvent {
            session_id,
            sequence: 3,
            event_id: Id::new_v4(),
            occurred_at: timestamp(),
            previous_hash: Some(completed.hash()),
            hash: EventHash::ZERO,
            payload: EventPayload::SessionCompleted,
        };
        duplicate.hash = duplicate.canonical_hash();

        let error =
            EventLog::from_events(session_id, vec![started, completed, duplicate]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidLifecycle);
    }
}
