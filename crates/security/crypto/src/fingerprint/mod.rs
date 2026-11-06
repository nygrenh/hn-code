use crate::prelude::*;

use integrity_base::sha2::{Digest, Sha256};

/// Length of a static-key fingerprint (SHA-256 output).
pub const FINGERPRINT_LEN: usize = 32;

/// Domain-separation tag for `MasterId = SHA-256(tag ‖ master_static_pub)`.
pub const MASTER_ID_TAG: &[u8; 16] = b"tau:master-id:v1";

/// Domain-separation tag for `DeviceId = SHA-256(tag ‖ device_static_pub)`.
pub const DEVICE_ID_TAG: &[u8; 16] = b"tau:device-id:v1";

/// Which identity a static-key fingerprint names.
///
/// Each domain has its own tag, so one key never yields equal master and
/// device ids.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FingerprintDomain {
    /// `MasterId`, derived from the master's Noise static key.
    MasterId,
    /// `DeviceId`, derived from a per-master device static key.
    DeviceId,
}

impl FingerprintDomain {
    /// Returns the domain-separation tag hashed before the key.
    pub const fn tag(self) -> &'static [u8; 16] {
        match self {
            Self::MasterId => MASTER_ID_TAG,
            Self::DeviceId => DEVICE_ID_TAG,
        }
    }
}

/// Computes `SHA-256(domain.tag() ‖ key)`.
///
/// The result is the raw identifier bytes that `tau-id-base` wraps. This
/// function is pure, does not allocate, and cannot fail or panic.
pub fn static_key_fingerprint(
    domain: FingerprintDomain,
    key: &StaticPublicKey,
) -> [u8; FINGERPRINT_LEN] {
    let mut hasher = Sha256::new();
    hasher.update(domain.tag());
    hasher.update(key.as_bytes());
    hasher.finalize().into()
}
