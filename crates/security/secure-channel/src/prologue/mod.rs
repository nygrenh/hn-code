use crate::prelude::*;

use std::fmt;

use crypto::{FINGERPRINT_LEN, FingerprintDomain};

/// Channel-family label that starts every prologue; changes only if L1/L2 do.
pub const PROLOGUE_LABEL: &[u8; 16] = b"hn-code/noise/1\0";

/// Prologue length: label plus a 32-byte `MasterId`.
pub const PROLOGUE_LEN: usize = PROLOGUE_LABEL.len() + FINGERPRINT_LEN;

/// Noise prologue `b"hn-code/noise/1\0" ‖ master_id` (S3-2 §1.2).
///
/// Both peers hash it into the handshake, so a client that targets a
/// different master fails the handshake.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub struct ChannelPrologue([u8; PROLOGUE_LEN]);

impl ChannelPrologue {
    /// Builds the prologue for the raw `MasterId` bytes the client intends to reach.
    pub fn for_master_id(master_id: [u8; FINGERPRINT_LEN]) -> Self {
        let mut bytes = [0; PROLOGUE_LEN];
        let (label, id) = bytes.split_at_mut(PROLOGUE_LABEL.len());
        label.copy_from_slice(PROLOGUE_LABEL);
        id.copy_from_slice(&master_id);
        Self(bytes)
    }

    /// Builds the prologue for the master that owns `master_key`.
    pub fn for_master_key(master_key: &StaticPublicKey) -> Self {
        Self::for_master_id(master_key.fingerprint(FingerprintDomain::MasterId))
    }

    /// Returns the bound `MasterId` bytes.
    pub fn master_id(&self) -> [u8; FINGERPRINT_LEN] {
        let mut id = [0; FINGERPRINT_LEN];
        for (target, source) in id.iter_mut().zip(self.0.iter().skip(PROLOGUE_LABEL.len())) {
            *target = *source;
        }
        id
    }

    /// Borrows the encoded prologue.
    pub fn as_bytes(&self) -> &[u8; PROLOGUE_LEN] {
        &self.0
    }
}

impl fmt::Debug for ChannelPrologue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ChannelPrologue(master_id=")?;
        for byte in self.master_id() {
            write!(formatter, "{byte:02x}")?;
        }
        formatter.write_str(")")
    }
}
