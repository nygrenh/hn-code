#![expect(unused_imports, reason = "model re-exports are feature-dependent")]
use crate::prelude::*;
#[expect(unused_imports, reason = "model re-exports are feature-dependent")]
use base::BoxFuture;
use event_log::{EventLog, LogEvent};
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
    /// # Errors
    ///
    /// Returns the adapter's source-preserving persistence error.
    fn load<'a>(
        &'a self,
        session_id: SessionId,
    ) -> BoxFuture<'a, Result<Vec<LogEvent>, Self::Error>>;

    /// Persists a validated event prefix for a session.
    ///
    /// # Errors
    ///
    /// Implementations document whether cancellation can leave a durable
    /// prefix; callers reload before retrying an uncertain operation.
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
    pub(crate) checkpoints: Vec<Checkpoint>,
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

    /// Borrows projected checkpoints in event order.
    pub fn checkpoints(&self) -> &[Checkpoint] {
        &self.checkpoints
    }
}

/// A validated replica aggregate. Its state is private to this crate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Replica {
    pub(crate) session_id: SessionId,
    pub(crate) log: EventLog,
    pub(crate) status: ReplicaStatus,
    pub(crate) messages: Vec<String>,
    pub(crate) checkpoints: Vec<Checkpoint>,
}
