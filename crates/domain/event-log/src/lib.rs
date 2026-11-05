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
//! let mut log = EventLog::new(SessionId::new().unwrap());
//! log.append(EventId::new().unwrap(), Timestamp::UNIX_EPOCH, EventPayload::SessionStarted)?;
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

pub use approval::{ToolApprovalDecision, ToolApprovalOutcome};
pub use event::{
    AssistantResponse, EventHash, EventPayload, ExecutionOutcome, ExecutionResult, LogEvent,
};
pub use id_base::{EventId, RequestId, SessionId};
pub use log::EventLog;
pub use time_base::Timestamp;

/// Maximum UTF-8 byte length of a persisted event kind.
pub const MAX_EVENT_KIND_BYTES: usize = 64;

/// Maximum UTF-8 byte length of a persisted event body.
pub const MAX_EVENT_BODY_BYTES: usize = 1_048_576;

/// Maximum UTF-8 byte length of durable assistant response content.
pub const MAX_ASSISTANT_RESPONSE_CONTENT_BYTES: usize = 256 * 1024;

mod approval;
mod event;
mod log;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
