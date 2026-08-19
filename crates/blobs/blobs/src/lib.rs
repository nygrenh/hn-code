//! Content-addressed bounded blob values and storage port.
#![forbid(unsafe_code)]

use base::BoxFuture;
use sha2::{Digest, Sha256};
use std::{fmt, str::FromStr};

error_base::define_error!(
    Error,
    ErrorKind,
    blobs_err {
        InvalidDigest,
        TooLarge,
        NotFound,
        Io,
        Conflict,
        Internal
    }
);

#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
/// SHA-256 content identity with a fixed lowercase hexadecimal representation.
pub struct BlobDigest([u8; 32]);

impl BlobDigest {
    /// Computes the content identity of `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }
    /// Returns the fixed-width digest bytes.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for BlobDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BlobDigest({self})")
    }
}
impl fmt::Display for BlobDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}
impl FromStr for BlobDigest {
    type Err = Error;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(blobs_err!(InvalidDigest, "blob digest is invalid"));
        }
        let mut output = [0_u8; 32];
        for (slot, chunk) in output.iter_mut().zip(value.as_bytes().chunks_exact(2)) {
            let text = std::str::from_utf8(chunk)
                .map_err(|error| blobs_err!(InvalidDigest, "blob digest is invalid", error,))?;
            *slot = u8::from_str_radix(text, 16)
                .map_err(|error| blobs_err!(InvalidDigest, "blob digest is invalid", error,))?;
        }
        Ok(Self(output))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
/// Validated in-memory blob whose digest matches its bytes.
pub struct Blob {
    digest: BlobDigest,
    bytes: Vec<u8>,
}
impl Blob {
    /// Validates an in-memory blob against an allocation boundary.
    ///
    /// # Errors
    /// Returns [`ErrorKind::TooLarge`] before hashing when `bytes` exceeds `max_size`.
    pub fn new(bytes: Vec<u8>, max_size: usize) -> Result<Self, Error> {
        if bytes.len() > max_size {
            return Err(blobs_err!(TooLarge, "blob exceeds size limit"));
        }
        Ok(Self {
            digest: BlobDigest::of(&bytes),
            bytes,
        })
    }
    /// Returns the content identity.
    pub const fn digest(&self) -> BlobDigest {
        self.digest
    }
    /// Borrows the validated bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    /// Consumes the blob and returns its bytes.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

/// Open asynchronous content-addressed store.
pub trait BlobStore: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;
    /// Atomically publishes a blob. Cancellation before publication exposes no partial blob.
    fn put<'a>(&'a self, blob: Blob) -> BoxFuture<'a, Result<BlobDigest, Self::Error>>;
    /// Reads and verifies a blob, rejecting oversized stored content before allocation.
    fn get<'a>(
        &'a self,
        digest: BlobDigest,
        max_size: usize,
    ) -> BoxFuture<'a, Result<Option<Blob>, Self::Error>>;
}

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn digest_round_trip_and_bounds() {
        let blob = Blob::new(b"tau".to_vec(), 3).expect("fixture is bounded");
        assert_eq!(
            blob.digest()
                .to_string()
                .parse::<BlobDigest>()
                .expect("generated digest parses"),
            blob.digest()
        );
        assert_eq!(
            Blob::new(vec![0; 4], 3).expect_err("oversized").kind(),
            ErrorKind::TooLarge
        );
        "../x".parse::<BlobDigest>().expect_err("invalid digest");
    }
}
