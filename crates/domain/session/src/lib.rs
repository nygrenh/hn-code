#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    session_err {
        InvalidLifecycle,
        InvalidEventLog
    }
);

pub mod lifecycle;
pub mod model;
pub mod repository;

pub use model::{
    AppendResult, Checkpoint, CommandIdentity, EventInput, IdempotencyKey, Session, SessionId,
    SessionSnapshot, SessionStatus,
};
pub use repository::SessionRepository;

pub mod prelude {
    pub use crate::{
        AppendResult, Checkpoint, CommandIdentity, Error, ErrorKind, EventInput, IdempotencyKey,
        Session, SessionRepository, SessionSnapshot, SessionStatus,
    };
}

pub mod re_exports {
    pub use domain::ProjectId;
    pub use event_log::{EventHash, EventPayload, LogEvent};
    pub use id_base::Id;
    pub use time_base::Timestamp;
}

#[cfg(test)]
mod tests;
