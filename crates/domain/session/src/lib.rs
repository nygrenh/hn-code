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
        InvalidEventLog
    }
);

mod lifecycle;
mod model;
mod repository;

pub use id_base::CommandIdentity;
pub use id_base::{EventId, RequestId, SessionId};
pub use model::{
    AppendResult, Checkpoint, EventInput, IdempotencyKey, Session, SessionSnapshot, SessionStatus,
};
pub use repository::SessionRepository;

/// Common session lifecycle imports.
pub mod prelude {
    pub use crate::{
        AppendResult, Checkpoint, CommandIdentity, Error, ErrorKind, EventId, EventInput,
        IdempotencyKey, RequestId, Session, SessionId, SessionRepository, SessionSnapshot,
        SessionStatus,
    };
}

/// Explicit session boundary exports. Raw UUID and digest aliases are not
/// re-exported from the domain facade.
pub mod re_exports {
    pub use domain::ProjectId;
    pub use event_log::{EventHash, EventPayload, LogEvent};
    pub use id_base::CommandIdentity;
    pub use id_base::{EventId, RequestId, SessionId};
    pub use time_base::Timestamp;
}

#[cfg(test)]
mod tests;
