//! Explicit replica boundary exports. Raw protocol values remain in the wire
//! DTO crate; the root API exposes semantic domain values.

pub use event_log::{EventHash, EventPayload, LogEvent};
pub use id_base::{EventId, SessionId};
pub use protocol::{WireEvent, WireEventPayload};
pub use time_base::Timestamp;
