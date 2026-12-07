#![forbid(unsafe_code)]
//! Secret storage for hn-code: the master Noise identity, client per-master device
//! credentials, and provider API keys.
//!
//! Only secrets live here; device registries and trust metadata belong to the
//! master database. Every operation is synchronous blocking I/O, so async
//! callers run it on a blocking pool (for example `spawn_blocking`) and own
//! any deadline.

pub use alias::{KeyAlias, SecretKind};
pub use file_store::FileKeyStore;
pub use os_store::OsKeyStore;
pub use secret::{DeviceCredential, MAX_PROVIDER_SECRET_LEN, ProviderSecret, WriteOnlySecret};
pub use store::KeyStore;

error_base::define_error!(
    Error,
    ErrorKind,
    key_store_err {
        InvalidAlias,
        InvalidData,
        NotFound,
        AlreadyExists,
        InsecurePermissions,
        Io,
        Crypto,
        Unavailable,
        Locked,
        AccessDenied
    }
);

mod alias;
mod file_store;
mod os_store;
mod record;
mod secret;
mod store;

#[cfg(test)]
mod tests;

/// Fuzz-only access to the record parser; never part of the production API.
#[cfg(feature = "fuzzing")]
#[doc(hidden)]
pub mod fuzz_support {
    /// Parses `bytes` as every record kind; must never panic.
    pub fn parse_record_bytes(bytes: &[u8]) {
        crate::record::fuzz_parse(bytes);
    }
}

pub mod prelude;

pub mod re_exports;
