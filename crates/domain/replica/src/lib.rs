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

pub mod core;
pub mod model;
pub mod wire;

pub use model::{Checkpoint, Replica, ReplicaSnapshot, ReplicaStatus, ReplicaStore};
pub use wire::{from_wire_event, to_wire_event};

pub mod prelude {
    pub use crate::{
        Checkpoint, Error, ErrorKind, Replica, ReplicaSnapshot, ReplicaStatus, ReplicaStore,
    };
}

pub mod re_exports {
    pub use event_log::{EventHash, EventPayload, LogEvent};
    pub use id_base::Id;
    pub use protocol::{WireEvent, WireEventPayload};
    pub use time_base::Timestamp;
}

#[cfg(test)]
mod tests;
