//! Session lifecycle and the open repository port used by application and
//! persistence adapters.
//!
//! [`Session`] owns lifecycle and event-log invariants. Snapshots, inputs, and
//! idempotency keys expose accessors rather than representation-bearing public
//! fields. [`SessionRepository`] is intentionally open for downstream storage
//! implementations; implementations must be `Send + Sync` and return futures
//! tied to the borrowed repository.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    session_err {
        InvalidLifecycle,
        InvalidEventLog,
        Entropy
    }
);

pub use id_base::CommandIdentity;
pub use id_base::{EventId, RequestId, SessionId};
pub use model::{
    AppendResult, Checkpoint, CreateResult, EventInput, ExecutionAttemptReservation,
    IdempotencyKey, Session, SessionSnapshot, SessionStatus,
};
pub use repository::{
    MAX_SESSION_EVENT_PAGE_EVENTS, MAX_SESSION_LIST_PAGE_SESSIONS, SessionEventPage,
    SessionListPage, SessionRepository, SessionSummary,
};

mod lifecycle;
mod model;
mod repository;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
