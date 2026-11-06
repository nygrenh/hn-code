use crate::prelude::*;

use std::fmt;

use sha2::{Digest as _, Sha256};

/// An incremental SHA-256 hasher, optionally prefixed with a [`DomainTag`].
#[derive(Clone)]
pub struct Sha256Hasher(Sha256);

impl Sha256Hasher {
    /// Starts an untagged hash.
    pub fn new() -> Self {
        Self(Sha256::new())
    }

    /// Starts a hash whose input begins with `tag`.
    pub fn tagged(tag: DomainTag) -> Self {
        let mut hasher = Self::new();
        hasher.update(tag.as_bytes());
        hasher
    }

    /// Appends `bytes` to the hashed input.
    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    /// Finishes the hash.
    pub fn finalize(self) -> Sha256Digest {
        Sha256Digest::from_bytes(self.0.finalize().into())
    }
}

impl Default for Sha256Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Sha256Hasher {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Sha256Hasher")
            .finish_non_exhaustive()
    }
}

/// An incremental [`BlobDigest`] over streamed blob content.
#[derive(Clone, Debug, Default)]
pub struct BlobHasher(Sha256Hasher);

impl BlobHasher {
    /// Starts a blob digest.
    pub fn new() -> Self {
        Self(Sha256Hasher::new())
    }

    /// Appends blob bytes.
    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    /// Finishes the blob digest.
    pub fn finalize(self) -> BlobDigest {
        BlobDigest::from_bytes(self.0.finalize().into_bytes())
    }
}
