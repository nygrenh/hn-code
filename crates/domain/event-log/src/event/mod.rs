use crate::{Error, ErrorKind};
use id_base::Id;
use integrity_base::{
    Digest,
    sha2::{Digest as Sha2Digest, Sha256},
};
use time_base::Timestamp;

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
    Message {
        content: String,
    },
    Checkpoint {
        label: String,
    },
    SessionCompleted,
    /// An event introduced by a newer protocol version.
    ///
    /// The event log keeps the type and canonical body opaque so replicas can
    /// persist and forward events they do not yet understand.
    Unknown {
        event_type: String,
        data: String,
    },
}

impl EventPayload {
    pub fn kind(&self) -> &str {
        match self {
            Self::SessionStarted => "session_started",
            Self::Message { .. } => "message",
            Self::Checkpoint { .. } => "checkpoint",
            Self::SessionCompleted => "session_completed",
            Self::Unknown { event_type, .. } => event_type,
        }
    }

    pub fn body(&self) -> &str {
        match self {
            Self::SessionStarted | Self::SessionCompleted => "",
            Self::Message { content } | Self::Checkpoint { label: content } => content,
            Self::Unknown { data, .. } => data,
        }
    }

    pub fn from_storage(kind: &str, body: String) -> Result<Self, Error> {
        match kind {
            "session_started" if body.is_empty() => Ok(Self::SessionStarted),
            "session_started" => Err(event_log_err!(
                InvalidPayload,
                "session-started event must not contain a body",
            )),
            "message" => Ok(Self::Message { content: body }),
            "checkpoint" => Ok(Self::Checkpoint { label: body }),
            "session_completed" if body.is_empty() => Ok(Self::SessionCompleted),
            "session_completed" => Err(event_log_err!(
                InvalidPayload,
                "session-completed event must not contain a body",
            )),
            _ => Ok(Self::Unknown {
                event_type: kind.to_owned(),
                data: body,
            }),
        }
    }

    fn encode_canonical(&self, output: &mut Vec<u8>) {
        put_bytes(output, self.kind().as_bytes());
        put_bytes(output, self.body().as_bytes());
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LogEvent {
    pub(crate) session_id: Id,
    pub(crate) sequence: u64,
    pub(crate) event_id: Id,
    pub(crate) occurred_at: Timestamp,
    pub(crate) previous_hash: Option<EventHash>,
    pub(crate) hash: EventHash,
    pub(crate) payload: EventPayload,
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

fn put_bytes(output: &mut Vec<u8>, bytes: &[u8]) {
    output.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    output.extend_from_slice(bytes);
}

fn hash_bytes(bytes: &[u8]) -> Digest {
    Sha256::digest(bytes).into()
}
