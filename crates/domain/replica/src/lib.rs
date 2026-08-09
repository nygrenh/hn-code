//! A validated replica projection for protocol events.
//!
//! The replica is the explicit protocol/domain boundary: [`from_wire_event`]
//! validates and converts a wire DTO, while [`to_wire_event`] performs the
//! reverse representation conversion. The free functions intentionally remain
//! in this crate because replica owns both sides of that boundary.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    replica_err {
        InvalidEvent,
        InvalidProjection,
        Store
    }
);

mod core;
mod model;
mod wire;

pub use id_base::SessionId;
pub use model::{Checkpoint, Replica, ReplicaSnapshot, ReplicaStatus, ReplicaStore};
pub use wire::{from_wire_event, to_wire_event};

pub mod prelude {
    pub use crate::{
        Checkpoint, Error, ErrorKind, Replica, ReplicaSnapshot, ReplicaStatus, ReplicaStore,
    };
}

/// Explicit replica boundary exports. Raw protocol values remain in the wire
/// DTO crate; the root API exposes semantic domain values.
pub mod re_exports {
    pub use event_log::{EventHash, EventPayload, LogEvent};
    pub use id_base::{EventId, SessionId};
    pub use protocol::{WireEvent, WireEventPayload};
    pub use time_base::Timestamp;
}

#[cfg(test)]
mod tests;
