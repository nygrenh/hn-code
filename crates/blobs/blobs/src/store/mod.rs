use crate::prelude::*;

use std::{collections::HashSet, path::PathBuf, time::Duration};

use base::BoxFuture;
use time_base::Timestamp;

/// Identity and size of a stored blob.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BlobInfo {
    digest: BlobDigest,
    size: u64,
}

impl BlobInfo {
    /// Pairs a digest with the size of the content it identifies.
    pub const fn new(digest: BlobDigest, size: u64) -> Self {
        Self { digest, size }
    }
    /// Returns the content identity.
    pub const fn digest(&self) -> BlobDigest {
        self.digest
    }
    /// Returns the content length in bytes.
    pub const fn size(&self) -> u64 {
        self.size
    }
}

/// A stored blob as seen by [`BlobStore::list`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BlobEntry {
    info: BlobInfo,
    modified: Timestamp,
}

impl BlobEntry {
    /// Builds a listing entry.
    pub const fn new(info: BlobInfo, modified: Timestamp) -> Self {
        Self { info, modified }
    }
    /// Returns the blob identity and size.
    pub const fn info(&self) -> BlobInfo {
        self.info
    }
    /// Returns when the blob was published or last re-put.
    pub const fn modified(&self) -> Timestamp {
        self.modified
    }
}

/// One verified slice of a blob.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BlobRange {
    bytes: Vec<u8>,
    total_size: u64,
}

impl BlobRange {
    /// Wraps a slice and the full blob size.
    pub const fn new(bytes: Vec<u8>, total_size: u64) -> Self {
        Self { bytes, total_size }
    }
    /// Borrows the slice bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    /// Consumes the range and returns its bytes.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
    /// Returns the full blob size.
    pub const fn total_size(&self) -> u64 {
        self.total_size
    }
}

/// What [`BlobStore::put_file`] must verify before publishing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PutExpect {
    max_size: u64,
    digest: Option<BlobDigest>,
    size: Option<u64>,
}

impl PutExpect {
    /// Accepts any content up to `max_size` bytes.
    pub const fn up_to(max_size: u64) -> Self {
        Self {
            max_size,
            digest: None,
            size: None,
        }
    }
    /// Additionally requires content that hashes to `digest`.
    #[must_use]
    pub const fn with_digest(mut self, digest: BlobDigest) -> Self {
        self.digest = Some(digest);
        self
    }
    /// Additionally requires exactly `size` bytes.
    #[must_use]
    pub const fn with_size(mut self, size: u64) -> Self {
        self.size = Some(size);
        self
    }
    /// Returns the size cap.
    pub const fn max_size(&self) -> u64 {
        self.max_size
    }
    /// Returns the required digest, if any.
    pub const fn digest(&self) -> Option<BlobDigest> {
        self.digest
    }
    /// Returns the required size, if any.
    pub const fn size(&self) -> Option<u64> {
        self.size
    }
}

/// Input of [`BlobStore::collect_garbage`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GcRequest {
    referenced: HashSet<BlobDigest>,
    grace: Duration,
    now: Timestamp,
}

impl GcRequest {
    /// `referenced` is every digest the caller must keep; blobs younger than
    /// `grace` at `now` are also kept.
    pub const fn new(referenced: HashSet<BlobDigest>, grace: Duration, now: Timestamp) -> Self {
        Self {
            referenced,
            grace,
            now,
        }
    }
    /// Returns the digests that must be kept.
    pub const fn referenced(&self) -> &HashSet<BlobDigest> {
        &self.referenced
    }
    /// Returns the orphan grace period.
    pub const fn grace(&self) -> Duration {
        self.grace
    }
    /// Returns the caller's current time.
    pub const fn now(&self) -> Timestamp {
        self.now
    }
}

/// Outcome of [`BlobStore::collect_garbage`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GcReport {
    removed: Vec<BlobDigest>,
    freed_bytes: u64,
    temporaries_removed: usize,
}

impl GcReport {
    /// Builds a report.
    pub const fn new(
        removed: Vec<BlobDigest>,
        freed_bytes: u64,
        temporaries_removed: usize,
    ) -> Self {
        Self {
            removed,
            freed_bytes,
            temporaries_removed,
        }
    }
    /// Returns the deleted blobs.
    pub fn removed(&self) -> &[BlobDigest] {
        &self.removed
    }
    /// Returns the bytes freed by deleted blobs.
    pub const fn freed_bytes(&self) -> u64 {
        self.freed_bytes
    }
    /// Returns how many stale temporary files were removed.
    pub const fn temporaries_removed(&self) -> usize {
        self.temporaries_removed
    }
}

/// Open asynchronous per-session content-addressed store.
///
/// Every method isolates blocking filesystem and hashing work from async
/// workers and leaves deadlines to the caller. Dropping a returned future stops
/// the wait only: work already started runs to completion, and a publication
/// is either fully visible or absent at its digest path. Implementations must
/// not panic on blob, filesystem, deadline or cancellation failures.
pub trait BlobStore: Send + Sync {
    /// Adapter-owned semantic error type.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Hashes the file at `source` and durably publishes a copy under its digest.
    ///
    /// The source is left untouched. Content that already exists is verified
    /// and its age refreshed instead of rewritten.
    ///
    /// # Errors
    /// Fails when the source is missing or not a regular file, exceeds the
    /// size cap or quota, or violates `expect`; a violation publishes nothing.
    /// Operational failures keep their source.
    fn put_file<'a>(
        &'a self,
        source: PathBuf,
        expect: PutExpect,
    ) -> BoxFuture<'a, Result<BlobInfo, Self::Error>>;

    /// Reads up to `len` bytes at `offset` from the blob `digest`, which the
    /// caller knows to be `size` bytes long.
    ///
    /// # Errors
    /// Fails when the blob is missing, its on-disk size differs from `size`
    /// (corrupt), the range starts past the end, or `len` exceeds the
    /// adapter's chunk cap. Never returns partial bytes on error.
    fn open_range<'a>(
        &'a self,
        digest: BlobDigest,
        size: u64,
        offset: u64,
        len: usize,
    ) -> BoxFuture<'a, Result<BlobRange, Self::Error>>;

    /// Returns whether a regular blob file exists for `digest`.
    ///
    /// # Errors
    /// Operational filesystem failures only.
    fn exists<'a>(&'a self, digest: BlobDigest) -> BoxFuture<'a, Result<bool, Self::Error>>;

    /// Lists every stored blob in unspecified order.
    ///
    /// # Errors
    /// Operational filesystem failures only. Foreign files are ignored.
    fn list<'a>(&'a self) -> BoxFuture<'a, Result<Vec<BlobEntry>, Self::Error>>;

    /// Removes the blob `digest`; returns whether a file was removed.
    ///
    /// The caller is responsible for knowing the blob is unreferenced; use
    /// [`Self::collect_garbage`] for reference-aware cleanup.
    ///
    /// # Errors
    /// Operational filesystem failures only.
    fn delete<'a>(&'a self, digest: BlobDigest) -> BoxFuture<'a, Result<bool, Self::Error>>;

    /// Deletes unreferenced, aged blobs and stale temporary files.
    ///
    /// Never deletes a digest in `request.referenced()`, a blob younger than
    /// the grace period, a blob being written, or the target of a completed
    /// staged upload.
    ///
    /// # Errors
    /// Operational filesystem failures; blobs removed before the failure stay
    /// removed.
    fn collect_garbage<'a>(
        &'a self,
        request: GcRequest,
    ) -> BoxFuture<'a, Result<GcReport, Self::Error>>;
}
