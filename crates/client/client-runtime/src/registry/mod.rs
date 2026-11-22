//! Pinned master keys and the invites UIs collect.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::fmt;

use client_state::view::PairingTicket;
use id_base::MasterId;

/// A master's Noise static public key, pinned from an invite.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MasterKey([u8; 32]);

impl MasterKey {
    /// Wraps key bytes taken from an invite.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// The key bytes.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// The identity this key derives (S3-1 §7.2).
    pub fn master_id(&self) -> MasterId {
        MasterId::from_static_pub(&self.0)
    }
}

impl From<[u8; 32]> for MasterKey {
    fn from(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
}

impl fmt::Debug for MasterKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "MasterKey({})",
            self.master_id().to_short_string()
        )
    }
}

/// An invite the UI collected (paste, QR or argument). Debug redacts the code.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Invite {
    /// The master's pinned static key.
    pub master_key: MasterKey,
    /// Local label.
    pub label: String,
    /// Endpoints to try, in order.
    pub endpoints: Vec<String>,
    /// What to redeem once the master answers unpaired.
    pub ticket: PairingTicket,
}
