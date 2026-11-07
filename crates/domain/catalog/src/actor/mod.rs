//! Attribution and the idempotency scope derived from it.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use id_base::{DeviceId, MasterId};

/// Who performed a catalog mutation (`ACTOR(p)` columns, S3-3 §0).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Actor {
    /// The master itself, for recovery and local administration.
    Master,
    /// A paired device.
    Device(DeviceId),
}

/// Idempotency scope: the device id, or the master id for [`Actor::Master`].
///
/// Both are fingerprints from one derivation, so no sentinel is needed.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ActorKey([u8; 32]);

impl ActorKey {
    /// Derives the scope of `actor` on the master identified by `master`.
    #[must_use]
    pub const fn of(actor: Actor, master: MasterId) -> Self {
        match actor {
            Actor::Master => Self(master.into_bytes()),
            Actor::Device(device) => Self(device.into_bytes()),
        }
    }

    /// Wraps stored key bytes.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Returns the stored key bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}
