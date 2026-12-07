#![forbid(unsafe_code)]
//! hn-code's Noise key types and static-key fingerprints.
//!
//! Persistence lives in `hn-code-key-store`; identifier newtypes (`MasterId`,
//! `DeviceId`) live in `hn-code-id-base` and wrap the raw fingerprints produced
//! here.

pub use fingerprint::{FINGERPRINT_LEN, FingerprintDomain, static_key_fingerprint};
pub use keys::{NoiseKeyPair, STATIC_KEY_LEN, StaticPublicKey, generate_noise_keypair};

error_base::define_error!(
    Error,
    ErrorKind,
    crypto_err {
        InvalidConfiguration,
        InvalidKeyLength { expected: usize, actual: usize },
        KeyMismatch,
        KeyGeneration
    }
);

/// The Noise pattern used by hn-code's secure channel.
pub const NOISE_PROTOCOL: &str = "Noise_XX_25519_ChaChaPoly_SHA256";

mod fingerprint;
mod keys;

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests;
