//! SHA-256 digests and domain-separated hashing for hn-code.
//!
//! Each hashed meaning has its own type: [`EventHash`] (stored event record,
//! tag [`DomainTag::EVENT_V1`]), [`BlobDigest`] (untagged content address), and
//! [`EnvironmentIdentity`] with its [`SourceIdentity`] (captured command environments).
//! [`Sha256Digest`] is the output of [`Sha256Hasher`] for domain hashes owned
//! by other crates (fingerprints, command and invite digests); those crates
//! wrap it in their own semantic type. Every tag lives in [`DomainTag`], so
//! tags are registered once and cannot collide.
//!
//! ```
//! use hn_code_integrity_base::{DomainTag, EventHash, Sha256Hasher};
//!
//! let record = b"record bytes";
//! let mut hasher = Sha256Hasher::tagged(DomainTag::EVENT_V1);
//! hasher.update(record);
//! assert_eq!(hasher.finalize().as_bytes(), EventHash::of_record(record).as_bytes());
//! ```
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    integrity_err {
        InvalidLength { expected: usize, actual: usize },
        InvalidHex
    }
);

pub use digest::{BlobDigest, EnvironmentIdentity, EventHash, Sha256Digest, SourceIdentity};
pub use hasher::{BlobHasher, Sha256Hasher};
pub use tag::DomainTag;

/// Byte length of every SHA-256 digest.
pub const DIGEST_LEN: usize = 32;

mod digest;
mod hasher;
mod tag;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
