//! Representation-level hashing support and semantic command identities.
//!
//! Protocol and storage layers may use [`Digest`] as their raw 32-byte
//! representation. Domain APIs use semantic hash types when the
//! interpretation matters.
#![forbid(unsafe_code)]

/// The raw SHA-256-sized byte representation used at boundaries.
pub type Digest = [u8; 32];

/// The small SHA-2 surface supported by Tau's hashing implementations.
pub mod sha2 {
    pub use ::sha2::{Digest, Sha256};
}

/// Commonly used Tau integrity types and hashing traits.
pub mod prelude;

/// Explicit compatibility exports for the supported hashing surface.
pub mod re_exports;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_is_a_raw_boundary_representation() {
        let digest: Digest = [7; 32];

        assert_eq!(digest.len(), 32);
    }
}
