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

pub use id_base::SessionId;
pub use model::{Checkpoint, Replica, ReplicaSnapshot, ReplicaStatus, ReplicaStore};
pub use wire::{from_wire_event, to_wire_event};

mod core;
mod model;
mod wire;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
