use crate::prelude::*;

use id_base::{DeviceId, MasterId};

/// Length of a static-key fingerprint (SHA-256 output).
pub const FINGERPRINT_LEN: usize = 32;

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

/// Computes the raw `MasterId` or `DeviceId` bytes of `key`.
///
/// Delegates to `hn-code-id-base`, the single owner of the derivation. This
/// function is pure, does not allocate, and cannot fail or panic.
pub fn static_key_fingerprint(
    domain: FingerprintDomain,
    key: &StaticPublicKey,
) -> [u8; FINGERPRINT_LEN] {
    match domain {
        FingerprintDomain::MasterId => MasterId::from_static_pub(key.as_bytes()).into_bytes(),
        FingerprintDomain::DeviceId => DeviceId::from_static_pub(key.as_bytes()).into_bytes(),
    }
}
