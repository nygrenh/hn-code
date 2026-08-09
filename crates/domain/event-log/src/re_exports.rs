//! Explicit boundary exports for raw identifiers and timestamps used by
//! storage/protocol adapters. Domain code should prefer the root types.

pub use id_base::{EventId, SessionId};
pub use time_base::Timestamp;
