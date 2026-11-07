//! Attribution of queue changes.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use id_base::DeviceId;
use time_base::Timestamp;

/// Who caused a change. Derived from the connection, never from a request body.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Actor {
    /// The master itself.
    Master,
    /// A paired device.
    Device(DeviceId),
}

/// Who changed something and when. A passive record with no invariants.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Attribution {
    /// The actor.
    pub by: Actor,
    /// The commit time.
    pub at: Timestamp,
}
