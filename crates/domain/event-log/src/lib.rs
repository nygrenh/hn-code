//! A validated append-only event log.
//!
//! [`EventLog`] owns sequence, lifecycle, and hash-chain invariants. Raw
//! protocol or persistence records must cross an explicit conversion such as
//! [`LogEvent::from_storage`] before they can be used as domain events. The
//! replica crate owns the separate wire conversion because it also owns the
//! protocol dependency.
//!
//! ```
//! use tau_event_log::{EventId, EventLog, EventPayload, SessionId, Timestamp};
//!
//! # fn main() -> Result<(), tau_event_log::Error> {
//! let mut log = EventLog::new(SessionId::new());
//! log.append(EventId::new(), Timestamp::UNIX_EPOCH, EventPayload::SessionStarted)?;
//! assert_eq!(log.events().len(), 1);
//! # Ok(())
//! # }
//! ```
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

mod event;
mod log;

pub use event::{EventHash, EventPayload, LogEvent};
pub use id_base::{EventId, SessionId};
pub use log::EventLog;
pub use time_base::Timestamp;

pub mod prelude {
    pub use crate::{Error, ErrorKind, EventHash, EventLog, EventPayload, LogEvent};
}

/// Explicit boundary exports for raw identifiers and timestamps used by
/// storage/protocol adapters. Domain code should prefer the root types.
pub mod re_exports {
    pub use id_base::{EventId, SessionId};
    pub use time_base::Timestamp;
}

#[cfg(test)]
mod tests;
