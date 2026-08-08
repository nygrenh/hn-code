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

pub use model::{Checkpoint, EventInput, Session, SessionId, SessionSnapshot, SessionStatus};
pub use repository::SessionRepository;

pub mod prelude {
    pub use crate::{
        Checkpoint, Error, ErrorKind, EventInput, Session, SessionRepository, SessionSnapshot,
        SessionStatus,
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
