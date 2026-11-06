#![forbid(unsafe_code)]
//! Tau's Noise key types and static-key fingerprints.
//!
//! Persistence lives in `tau-key-store`; identifier newtypes (`MasterId`,
//! `DeviceId`) live in `tau-id-base` and wrap the raw fingerprints produced
//! here.

pub use fingerprint::{
    DEVICE_ID_TAG, FINGERPRINT_LEN, FingerprintDomain, MASTER_ID_TAG, static_key_fingerprint,
};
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

/// The Noise pattern used by Tau's secure channel.
pub const NOISE_PROTOCOL: &str = "Noise_XX_25519_ChaChaPoly_SHA256";

mod fingerprint;
mod keys;

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests;
