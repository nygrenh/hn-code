#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    event_log_err {
        InvalidEvent,
        InvalidLifecycle,
        SequenceBreak,
        HashBreak,
        InvalidPayload,
        SequenceOverflow
    }
);

pub mod event;
pub mod log;

pub use event::{EventHash, EventPayload, LogEvent};
pub use log::EventLog;

pub mod prelude {
    pub use crate::{Error, ErrorKind, EventHash, EventLog, EventPayload, LogEvent};
}

pub mod re_exports {
    pub use id_base::Id;
    pub use time_base::Timestamp;
}

#[cfg(test)]
mod tests;
