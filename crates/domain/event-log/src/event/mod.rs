use crate::prelude::*;
use id_base::{EventId, Id, RequestId, SessionId};
use integrity_base::{
    Digest,
    sha2::{Digest as Sha2Digest, Sha256},
};
use time_base::Timestamp;

const CANONICAL_DOMAIN: &[u8] = b"tau:event-log:v1";
const ASSISTANT_RESPONSE_KIND: &str = "assistant_response";

/// A validated durable model response correlated to its originating request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssistantResponse {
    request_id: RequestId,
    content: String,
    canonical_body: String,
}

impl AssistantResponse {
    /// Creates a bounded, non-empty response for a non-nil request identifier.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidPayload`] when the request identifier is nil,
    /// the content is empty, or it exceeds
    /// [`crate::MAX_ASSISTANT_RESPONSE_CONTENT_BYTES`]. This conversion is
    /// in-memory and has no partial state or external side effects.
    ///
    /// # Panics
    ///
    /// This method does not panic for any request identifier or UTF-8 content.
    pub fn try_new(request_id: RequestId, content: impl Into<String>) -> Result<Self, Error> {
        let content = content.into();
        if request_id.into_uuid() == Id::nil() {
            return Err(event_log_err!(
                InvalidPayload,
                "assistant response request id is invalid",
            ));
        }
        if content.is_empty() {
            return Err(event_log_err!(
                InvalidPayload,
                "assistant response content is empty",
            ));
        }
        if content.len() > crate::MAX_ASSISTANT_RESPONSE_CONTENT_BYTES {
            return Err(event_log_err!(
                InvalidPayload,
                "assistant response content exceeds the supported size",
            ));
        }
        let canonical_body = format!("{request_id}\n{content}");
        Ok(Self {
            request_id,
            content,
            canonical_body,
        })
    }

    /// Returns the originating request identifier.
    pub const fn request_id(&self) -> RequestId {
        self.request_id
    }

    /// Borrows the validated model content.
    pub fn content(&self) -> &str {
        &self.content
    }

    fn from_storage(body: String) -> Result<Self, Error> {
        let (request_id, content) = body.split_once('\n').ok_or_else(|| {
            event_log_err!(
                InvalidPayload,
                "assistant response body has no request correlation",
            )
        })?;
        let request_id = request_id
            .parse::<Id>()
            .map(RequestId::from_uuid)
            .map_err(|error| {
                event_log_err!(
                    InvalidPayload,
                    "assistant response request correlation is invalid",
                    error,
                )
            })?;
        let response = Self::try_new(request_id, content.to_owned())?;
        if response.canonical_body != body {
            return Err(event_log_err!(
                InvalidPayload,
                "assistant response body is not canonical",
            ));
        }
        Ok(response)
    }

    fn body(&self) -> &str {
        &self.canonical_body
    }
}

/// The canonical SHA-256 hash of a [`LogEvent`].
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct EventHash(Digest);

impl EventHash {
    /// The all-zero hash sentinel used while an event is being assembled.
    pub const ZERO: Self = Self([0; 32]);

    /// Borrows the raw hash bytes for a protocol or persistence boundary.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Converts a raw byte slice into an event hash after checking its length.
    ///
    /// This validates only the fixed-width representation. It does not
    /// recompute or verify the canonical hash for a particular event; callers
    /// must use the event-log validation APIs for that semantic check.
    /// The conversion performs no I/O or blocking and does not mutate the
    /// borrowed input or external state.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidEvent`] when `bytes` does not contain
    /// exactly 32 bytes. The input is borrowed and remains unchanged, and no
    /// hash value or other state is committed on error.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed input or any slice length.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        Self::try_from(bytes)
    }
}

impl From<Digest> for EventHash {
    fn from(bytes: Digest) -> Self {
        Self(bytes)
    }
}

impl From<EventHash> for Digest {
    fn from(hash: EventHash) -> Self {
        hash.0
    }
}

impl AsRef<[u8; 32]> for EventHash {
    fn as_ref(&self) -> &[u8; 32] {
        self.as_bytes()
    }
}

impl AsRef<[u8]> for EventHash {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl TryFrom<&[u8]> for EventHash {
    type Error = Error;

    fn try_from(bytes: &[u8]) -> Result<Self, Self::Error> {
        let bytes: Digest = bytes
            .try_into()
            .map_err(|_error| event_log_err!(InvalidEvent, "event hash must contain 32 bytes"))?;
        Ok(Self(bytes))
    }
}

/// A domain event payload. Unknown payloads are preserved only for local
/// storage/forwarding; sync admission rejects them until the protocol mapping
/// explicitly understands the event.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EventPayload {
    SessionStarted,
    Message {
        content: String,
    },
    AssistantResponse(AssistantResponse),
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
    /// Returns the stable event kind used by canonical storage encoding.
    pub fn kind(&self) -> &str {
        match self {
            Self::SessionStarted => "session_started",
            Self::Message { .. } => "message",
            Self::AssistantResponse(_) => ASSISTANT_RESPONSE_KIND,
            Self::Checkpoint { .. } => "checkpoint",
            Self::SessionCompleted => "session_completed",
            Self::Unknown { event_type, .. } => event_type,
        }
    }

    /// Returns the canonical body used by storage and hash calculation.
    pub fn body(&self) -> &str {
        match self {
            Self::SessionStarted | Self::SessionCompleted => "",
            Self::Message { content } | Self::Checkpoint { label: content } => content,
            Self::AssistantResponse(response) => response.body(),
            Self::Unknown { data, .. } => data,
        }
    }

    /// Validates the canonical persistence representation of this payload.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidPayload`] when the kind is empty or exceeds
    /// [`crate::MAX_EVENT_KIND_BYTES`], the body exceeds
    /// [`crate::MAX_EVENT_BODY_BYTES`], or an `Unknown` payload aliases a
    /// reserved known kind. Validation is read-only and performs no I/O.
    ///
    /// # Panics
    ///
    /// This method does not panic for any UTF-8 kind or body.
    pub fn validate(&self) -> Result<(), Error> {
        let kind = self.kind();
        if kind.is_empty() || kind.len() > crate::MAX_EVENT_KIND_BYTES {
            return Err(event_log_err!(
                InvalidPayload,
                "event kind length is outside the supported range",
            ));
        }
        if self.body().len() > crate::MAX_EVENT_BODY_BYTES {
            return Err(event_log_err!(
                InvalidPayload,
                "event body exceeds the supported size",
            ));
        }
        if matches!(self, Self::Unknown { .. })
            && matches!(
                kind,
                "session_started"
                    | "message"
                    | ASSISTANT_RESPONSE_KIND
                    | "checkpoint"
                    | "session_completed"
            )
        {
            return Err(event_log_err!(
                InvalidPayload,
                "unknown event payload aliases a reserved event kind",
            ));
        }
        Ok(())
    }

    /// Decodes a storage kind/body pair into a domain payload.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidPayload`] when a known unit event contains
    /// a body. Unknown event kinds are retained as opaque payloads.
    /// The owned body is consumed only into the returned payload; an error
    /// returns no partially constructed payload or external state change.
    /// This conversion performs no I/O or blocking.
    ///
    /// # Panics
    ///
    /// This method does not panic for any event kind or body, including
    /// malformed known-unit combinations.
    pub fn from_storage(kind: &str, body: String) -> Result<Self, Error> {
        let payload = match kind {
            "session_started" if body.is_empty() => Ok(Self::SessionStarted),
            "session_started" => Err(event_log_err!(
                InvalidPayload,
                "session-started event must not contain a body",
            )),
            "message" => Ok(Self::Message { content: body }),
            ASSISTANT_RESPONSE_KIND => Ok(Self::AssistantResponse(
                AssistantResponse::from_storage(body)?,
            )),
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
        }?;
        payload.validate()?;
        Ok(payload)
    }

    fn encode_canonical(&self, output: &mut Vec<u8>) {
        put_bytes(output, self.kind().as_bytes());
        put_bytes(output, self.body().as_bytes());
    }
}

/// A domain event with a validated intrinsic hash.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LogEvent {
    pub(crate) session_id: SessionId,
    pub(crate) sequence: u64,
    pub(crate) event_id: EventId,
    pub(crate) occurred_at: Timestamp,
    pub(crate) previous_hash: Option<EventHash>,
    pub(crate) hash: EventHash,
    pub(crate) payload: EventPayload,
}

impl LogEvent {
    /// Creates a locally-owned event and calculates its canonical hash.
    ///
    /// This constructor establishes intrinsic event validity but does not
    /// establish neighboring sequence or lifecycle rules. Use
    /// [`crate::EventLog::from_events`] or [`crate::EventLog::append_verified`] for those
    /// chain-dependent checks.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::SequenceBreak`] when `sequence` is zero.
    /// No event is returned or externally committed on error. This is a
    /// pure in-memory conversion and performs no I/O or blocking.
    ///
    /// # Panics
    ///
    /// This method does not panic for any sequence, timestamp, hash, or
    /// payload value.
    pub fn new(
        session_id: SessionId,
        sequence: u64,
        event_id: EventId,
        occurred_at: Timestamp,
        previous_hash: Option<EventHash>,
        payload: EventPayload,
    ) -> Result<Self, Error> {
        if sequence == 0 {
            return Err(event_log_err!(
                SequenceBreak,
                "event sequence must be positive",
            ));
        }
        payload.validate()?;
        let mut event = Self {
            session_id,
            sequence,
            event_id,
            occurred_at,
            previous_hash,
            hash: EventHash::ZERO,
            payload,
        };
        event.hash = event.canonical_hash();
        Ok(event)
    }

    /// Returns the session that owns this event.
    pub fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Returns the one-based position of this event in its session log.
    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    /// Returns this event's semantic identifier.
    pub fn event_id(&self) -> EventId {
        self.event_id
    }

    /// Returns the event timestamp.
    pub fn occurred_at(&self) -> Timestamp {
        self.occurred_at
    }

    /// Returns the preceding hash in the chain, if this is not the first
    /// event.
    pub fn previous_hash(&self) -> Option<EventHash> {
        self.previous_hash
    }

    /// Returns this event's stored canonical hash.
    pub fn hash(&self) -> EventHash {
        self.hash
    }

    /// Borrows the payload without exposing the event representation.
    pub fn payload(&self) -> &EventPayload {
        &self.payload
    }

    /// Verifies that the stored hash matches the event's canonical contents.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::HashBreak`] when the hash does not match.
    /// Verification is read-only: it does not mutate the event or commit
    /// external state, and performs no I/O or blocking.
    ///
    /// # Panics
    ///
    /// This method does not panic for an invalid hash or any event contents.
    pub fn verify(&self) -> Result<(), Error> {
        if self.hash != self.canonical_hash() {
            return Err(event_log_err!(
                HashBreak,
                format!("event {} has an invalid hash", self.sequence),
            ));
        }
        Ok(())
    }

    /// Calculates the hash that should be stored for this event.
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

    /// Constructs an event from a persistence representation.
    ///
    /// This validates intrinsic event invariants (a positive sequence and the
    /// canonical hash). Relationships with neighboring events remain the
    /// responsibility of [`crate::EventLog::from_events`] or
    /// [`crate::EventLog::append_verified`].
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::SequenceBreak`] for a zero sequence or
    /// [`ErrorKind::HashBreak`] for a mismatched hash.
    /// The conversion is read-only with respect to the supplied values and
    /// performs no I/O or blocking; no partially constructed event is
    /// exposed on error.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed persistence values or any
    /// sequence, timestamp, hash, or payload combination.
    pub fn from_storage(
        session_id: SessionId,
        sequence: u64,
        event_id: EventId,
        occurred_at: Timestamp,
        previous_hash: Option<EventHash>,
        hash: EventHash,
        payload: EventPayload,
    ) -> Result<Self, Error> {
        let event = Self::new(
            session_id,
            sequence,
            event_id,
            occurred_at,
            previous_hash,
            payload,
        )?;
        if event.hash != hash {
            return Err(event_log_err!(
                HashBreak,
                "persisted event hash does not match canonical contents",
            ));
        }
        Ok(Self { hash, ..event })
    }
}

fn put_bytes(output: &mut Vec<u8>, bytes: &[u8]) {
    output.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    output.extend_from_slice(bytes);
}

fn hash_bytes(bytes: &[u8]) -> Digest {
    Sha256::digest(bytes).into()
}
