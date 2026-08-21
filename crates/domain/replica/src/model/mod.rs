use crate::prelude::*;
use event_log::{AssistantResponse, EventLog, LogEvent};
use id_base::SessionId;

/// An open, object-compatible persistence port for replica event histories.
///
/// Downstream adapters may implement this trait. Implementors must preserve
/// event validation, be `Send + Sync`, and keep each returned future tied to
/// the borrow of the store.
pub trait ReplicaStore: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Loads a session's persisted event history.
    ///
    /// This operation is read-only and returns the complete validated event
    /// prefix in ascending sequence order. Implementations may materialize the
    /// history before returning it, but must document any resource bound or
    /// stronger paging guarantee provided by a concrete adapter.
    ///
    /// # Errors
    ///
    /// Returns the adapter's source-preserving persistence error for malformed
    /// persisted data, a session mismatch, or an operational storage failure.
    /// A failed load does not imply an empty history or an absent session.
    ///
    /// The caller owns the deadline and cancellation policy. Implementations
    /// must observe cancellation at their asynchronous I/O points. The method
    /// has no durable partial commit: cancellation or error leaves the replica
    /// unchanged. Implementations must not block an async executor thread and
    /// must release any transaction, connection, or guard when the future
    /// completes, errors, or is dropped; no cleanup task may be detached.
    ///
    /// # Panics
    ///
    /// This operation must not panic for a missing or mismatched session,
    /// malformed persisted data, storage failure, deadline expiry, or
    /// cancellation.
    fn load<'a>(
        &'a self,
        session_id: SessionId,
    ) -> BoxFuture<'a, Result<Vec<LogEvent>, Self::Error>>;

    /// Persists a validated event prefix for a session.
    ///
    /// A successful append preserves ascending event sequence order and the
    /// event-log invariants. Duplicate events may be treated as already
    /// committed when the concrete adapter's event-log semantics allow it;
    /// out-of-order, wrong-session, or otherwise invalid input must be rejected
    /// without claiming success. Implementations must document whether the
    /// batch is all-or-nothing or may leave a durable prefix.
    ///
    /// # Errors
    ///
    /// Returns the adapter's source-preserving persistence error for invalid or
    /// wrong-session events, a semantic conflict, or an operational storage
    /// failure. An error does not by itself prove that no event from the batch
    /// was durably written.
    ///
    /// The caller owns the deadline and cancellation policy. Implementations
    /// must observe cancellation at their asynchronous I/O points. For an
    /// all-or-nothing adapter, cancellation before commit must roll back the
    /// batch; cancellation during or after commit may make the durable prefix
    /// uncertain. Callers must reload before retrying an uncertain operation.
    /// Implementations must not block an async executor thread, detach work, or
    /// leave transaction/connection cleanup to the caller after the future is
    /// dropped.
    ///
    /// # Panics
    ///
    /// This operation must not panic for invalid or wrong-session events,
    /// storage failure, deadline expiry, or cancellation.
    fn append<'a>(
        &'a self,
        session_id: SessionId,
        events: Vec<LogEvent>,
    ) -> BoxFuture<'a, Result<(), Self::Error>>;
}

/// The lifecycle state projected by a replica.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplicaStatus {
    Active,
    Completed,
}

/// A projected replica checkpoint.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Checkpoint {
    sequence: u64,
    label: String,
}

impl Checkpoint {
    pub(crate) fn new(sequence: u64, label: impl Into<String>) -> Self {
        Self {
            sequence,
            label: label.into(),
        }
    }

    /// Returns the event sequence that created this checkpoint.
    pub const fn sequence(&self) -> u64 {
        self.sequence
    }

    /// Returns the checkpoint label.
    pub fn label(&self) -> &str {
        &self.label
    }
}

/// A read-only projection of a validated replica.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplicaSnapshot {
    pub(crate) session_id: SessionId,
    pub(crate) status: ReplicaStatus,
    pub(crate) event_count: usize,
    pub(crate) last_sequence: u64,
    pub(crate) messages: Vec<String>,
    pub(crate) assistant_responses: Vec<AssistantResponse>,
    pub(crate) checkpoints: Vec<Checkpoint>,
    pub(crate) model_profile: Option<String>,
}

impl ReplicaSnapshot {
    /// Returns the session identifier.
    pub const fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Returns the projected lifecycle state.
    pub const fn status(&self) -> ReplicaStatus {
        self.status
    }

    /// Returns the number of events in the replica.
    pub const fn event_count(&self) -> usize {
        self.event_count
    }

    /// Returns the last event sequence, or zero for an empty projection.
    pub const fn last_sequence(&self) -> u64 {
        self.last_sequence
    }

    /// Borrows projected messages in event order.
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

    /// Returns the selected configured model profile, if received from the master.
    pub fn model_profile(&self) -> Option<&str> {
        self.model_profile.as_deref()
    }
}

/// A validated replica aggregate. Its state is private to this crate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Replica {
    pub(crate) session_id: SessionId,
    pub(crate) log: EventLog,
    pub(crate) status: ReplicaStatus,
    pub(crate) messages: Vec<String>,
    pub(crate) assistant_responses: Vec<AssistantResponse>,
    pub(crate) checkpoints: Vec<Checkpoint>,
    pub(crate) model_profile: Option<String>,
}
