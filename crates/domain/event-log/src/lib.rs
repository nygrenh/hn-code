#![forbid(unsafe_code)]

use id_base::Id;
use integrity_base::{
    Digest,
    sha2::{Digest as Sha2Digest, Sha256},
};
use time_base::Timestamp;

error_base::define_error!(
    Error,
    ErrorKind {
        InvalidEvent,
        SequenceBreak,
        HashBreak,
        InvalidPayload
    }
);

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
            .map_err(|_| Error::new(ErrorKind::InvalidEvent, "event hash must contain 32 bytes"))?;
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
            _ => Err(Error::new(
                ErrorKind::InvalidPayload,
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
        if self.hash != self.expected_hash() {
            return Err(Error::new(
                ErrorKind::HashBreak,
                format!("event {} has an invalid hash", self.sequence),
            ));
        }
        Ok(())
    }

    fn expected_hash(&self) -> EventHash {
        EventHash(hash_bytes(&self.canonical_bytes()))
    }

    fn canonical_bytes(&self) -> Vec<u8> {
        let mut output = Vec::with_capacity(128);
        output.push(1);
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
        let sequence = self.events.len() as u64 + 1;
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
            hash: event.expected_hash(),
            ..event
        };
        self.events.push(event.clone());
        Ok(event)
    }

    /// Appends an event received from another replica after validating the
    /// complete chain. Returns `false` when the exact event is already present.
    pub fn append_verified(&mut self, event: LogEvent) -> Result<bool, Error> {
        if event.sequence as usize <= self.events.len() {
            let existing = self
                .events
                .get(event.sequence.saturating_sub(1) as usize)
                .ok_or_else(|| Error::new(ErrorKind::SequenceBreak, "event sequence is invalid"))?;
            if existing == &event {
                return Ok(false);
            }
            return Err(Error::new(
                ErrorKind::SequenceBreak,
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
        let mut previous_hash = None;
        for (index, event) in self.events.iter().enumerate() {
            let expected_sequence = index as u64 + 1;
            if event.session_id != self.session_id || event.sequence != expected_sequence {
                return Err(Error::new(
                    ErrorKind::SequenceBreak,
                    format!("event sequence breaks at {expected_sequence}"),
                ));
            }
            if event.previous_hash != previous_hash {
                return Err(Error::new(
                    ErrorKind::HashBreak,
                    format!("event {} points at the wrong previous hash", event.sequence),
                ));
            }
            event.verify()?;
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
}
