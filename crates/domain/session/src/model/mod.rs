use crate::prelude::*;
use domain::ProjectId;
use event_log::{AssistantResponse, EventLog, EventPayload, LogEvent};
use id_base::{CommandIdentity, EventId, RequestId, SessionId};
use time_base::Timestamp;

/// A request/command pair used to make retries idempotent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IdempotencyKey {
    request_id: RequestId,
    command_identity: CommandIdentity,
}

/// The result of durably reserving an externally effectful execution attempt.
///
/// A matching [`Self::Existing`] reservation means a prior attempt may already
/// have run but has no committed terminal event, so callers must not launch it
/// again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExecutionAttemptReservation {
    /// This call atomically recorded the attempt before external execution.
    New,
    /// A prior matching call already recorded the attempt.
    Existing,
}

impl IdempotencyKey {
    /// Creates an idempotency key from its semantic components.
    pub const fn new(request_id: RequestId, command_identity: CommandIdentity) -> Self {
        Self {
            request_id,
            command_identity,
        }
    }

    /// Returns the retry request identifier.
    pub const fn request_id(&self) -> RequestId {
        self.request_id
    }

    /// Returns the stable identity of the requested command effect.
    pub const fn command_identity(&self) -> CommandIdentity {
        self.command_identity
    }
}

/// The result of an append operation, including the event already computed by
/// the domain aggregate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppendResult {
    session: Session,
    event: LogEvent,
    replayed: bool,
}

/// The durable result of an idempotent session creation command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreateResult {
    session: Session,
    replayed: bool,
}

impl CreateResult {
    /// Creates a result for a newly committed or replayed session creation.
    pub fn new(session: Session, replayed: bool) -> Self {
        Self { session, replayed }
    }

    /// Returns the created session and its initial event.
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// Reports whether this result was recovered from a prior commit.
    pub const fn replayed(&self) -> bool {
        self.replayed
    }
}

impl AppendResult {
    /// Creates an append result for a normal or replayed operation.
    pub fn new(session: Session, event: LogEvent, replayed: bool) -> Self {
        Self {
            session,
            event,
            replayed,
        }
    }

    /// Returns the resulting session state.
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// Returns the event associated with the append.
    pub fn event(&self) -> &LogEvent {
        &self.event
    }

    /// Reports whether the operation replayed an existing idempotent result.
    pub const fn replayed(&self) -> bool {
        self.replayed
    }
}

/// The lifecycle state of a session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionStatus {
    Active,
    Completed,
}

impl SessionStatus {
    /// Returns the stable lowercase storage spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Completed => "completed",
        }
    }
}

impl std::fmt::Display for SessionStatus {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl std::str::FromStr for SessionStatus {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "active" => Ok(Self::Active),
            "completed" => Ok(Self::Completed),
            _ => Err(session_err!(
                InvalidLifecycle,
                format!("unknown session status: {value}"),
            )),
        }
    }
}

/// A projected checkpoint in a session snapshot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Checkpoint {
    sequence: u64,
    label: String,
}

impl Checkpoint {
    /// Creates a checkpoint with a positive event sequence.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidLifecycle`] when `sequence` is zero. No
    /// checkpoint is returned or externally committed on error; this is a
    /// pure in-memory conversion.
    ///
    /// # Panics
    ///
    /// This method does not panic for any sequence or label.
    pub fn new(sequence: u64, label: impl Into<String>) -> Result<Self, Error> {
        if sequence == 0 {
            return Err(session_err!(
                InvalidLifecycle,
                "checkpoint sequence must be positive",
            ));
        }
        Ok(Self {
            sequence,
            label: label.into(),
        })
    }

    /// Returns the event sequence that created the checkpoint.
    pub const fn sequence(&self) -> u64 {
        self.sequence
    }

    /// Returns the checkpoint label.
    pub fn label(&self) -> &str {
        &self.label
    }
}

/// A read-only projection of a validated session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionSnapshot {
    pub(crate) id: SessionId,
    pub(crate) project_id: ProjectId,
    pub(crate) created_at: Timestamp,
    pub(crate) status: SessionStatus,
    pub(crate) event_count: usize,
    pub(crate) last_sequence: u64,
    pub(crate) messages: Vec<String>,
    pub(crate) assistant_responses: Vec<AssistantResponse>,
    pub(crate) checkpoints: Vec<Checkpoint>,
    pub(crate) model_profile: Option<String>,
}

impl SessionSnapshot {
    /// Returns the session identifier.
    pub const fn id(&self) -> SessionId {
        self.id
    }

    /// Returns the owning project identifier.
    pub const fn project_id(&self) -> ProjectId {
        self.project_id
    }

    /// Returns the session creation timestamp.
    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }

    /// Returns the current lifecycle status.
    pub const fn status(&self) -> SessionStatus {
        self.status
    }

    /// Returns the number of events in the session.
    pub const fn event_count(&self) -> usize {
        self.event_count
    }

    /// Returns the last event sequence, or zero for an empty projection.
    pub const fn last_sequence(&self) -> u64 {
        self.last_sequence
    }

    /// Borrows projected message contents in event order.
    pub fn messages(&self) -> &[String] {
        &self.messages
    }

    /// Borrows projected assistant responses in event order.
    pub fn assistant_responses(&self) -> &[AssistantResponse] {
        &self.assistant_responses
    }

    /// Borrows projected checkpoints in event order.
    pub fn checkpoints(&self) -> &[Checkpoint] {
        &self.checkpoints
    }

    /// Returns the selected configured model profile, if the session has one.
    pub fn model_profile(&self) -> Option<&str> {
        self.model_profile.as_deref()
    }
}

/// The validated session aggregate. Its state is private to this crate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Session {
    pub(crate) id: SessionId,
    pub(crate) project_id: ProjectId,
    pub(crate) created_at: Timestamp,
    pub(crate) status: SessionStatus,
    pub(crate) log: EventLog,
    pub(crate) messages: Vec<String>,
    pub(crate) assistant_responses: Vec<AssistantResponse>,
    pub(crate) checkpoints: Vec<Checkpoint>,
    pub(crate) model_profile: Option<String>,
}

/// An event append request. Event identifiers are generated by [`Self::new`]
/// unless the explicit persistence-boundary constructor is used.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventInput {
    pub(crate) event_id: EventId,
    pub(crate) occurred_at: Timestamp,
    pub(crate) payload: EventPayload,
}

impl EventInput {
    /// Creates an append request with a fresh event identifier.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Entropy`] with the identifier-generation failure
    /// as its source. No input is returned on error and no state is changed.
    ///
    /// # Panics
    ///
    /// This method does not panic when operating-system entropy is unavailable.
    pub fn new(occurred_at: Timestamp, payload: EventPayload) -> Result<Self, Error> {
        Ok(Self {
            event_id: EventId::new().map_err(|error| {
                session_err!(Entropy, "failed to generate event identifier", error,)
            })?,
            occurred_at,
            payload,
        })
    }

    /// Creates an append request with an explicit event identifier.
    pub const fn with_event_id(
        event_id: EventId,
        occurred_at: Timestamp,
        payload: EventPayload,
    ) -> Self {
        Self {
            event_id,
            occurred_at,
            payload,
        }
    }

    /// Returns the event identifier.
    pub const fn event_id(&self) -> EventId {
        self.event_id
    }

    /// Returns the event timestamp.
    pub const fn occurred_at(&self) -> Timestamp {
        self.occurred_at
    }

    /// Borrows the payload.
    pub fn payload(&self) -> &EventPayload {
        &self.payload
    }
}
