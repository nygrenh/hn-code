//! Invite code material; `Debug` never prints it.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

/// Domain tag of `SHA-256(tag ‖ salt ‖ code)`. The pairing service computes the
/// hash through the crypto layer; this crate only compares results.
pub const INVITE_CODE_HASH_TAG: &[u8] = b"hn-code:invite:v1";

redacted_bytes!(
    /// The 128-bit one-time invite code; shown once, never stored.
    InviteCode,
    16
);
redacted_bytes!(
    /// The per-invite salt of the stored code hash.
    InviteCodeSalt,
    16
);
redacted_bytes!(
    /// The salted hash of an invite code.
    InviteCodeHash,
    32
);
