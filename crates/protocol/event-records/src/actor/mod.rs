//! Who caused an event.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use id_base::DeviceId;
use serde::{Deserialize, Serialize};

/// The attributed actor of an event. Closed enum (E7); variant order is the
/// encoding: `0 = Master`, `1 = Device`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum Actor {
    /// The master itself.
    Master,
    /// A paired device.
    Device(DeviceId),
}
