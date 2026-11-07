#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

/// Size and concurrency bounds of one session's files.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FsLimits {
    max_blob_bytes: u64,
    max_session_bytes: u64,
    max_chunk_bytes: usize,
    max_staged_uploads: usize,
    max_staged_per_owner: usize,
    max_spool_bytes: u64,
}

impl FsLimits {
    /// 64 MiB blobs, 4 GiB per session, 48 KiB chunks, 4 staged uploads
    /// (2 per device) and 16 MiB spools.
    pub const DEFAULT: Self = Self {
        max_blob_bytes: 64 * 1024 * 1024,
        max_session_bytes: 4 * 1024 * 1024 * 1024,
        max_chunk_bytes: 48 * 1024,
        max_staged_uploads: 4,
        max_staged_per_owner: 2,
        max_spool_bytes: 16 * 1024 * 1024,
    };

    /// Sets the largest single blob or upload.
    #[must_use]
    pub const fn with_max_blob_bytes(mut self, bytes: u64) -> Self {
        self.max_blob_bytes = bytes;
        self
    }
    /// Sets the total bytes of blobs plus declared staged uploads.
    #[must_use]
    pub const fn with_max_session_bytes(mut self, bytes: u64) -> Self {
        self.max_session_bytes = bytes;
        self
    }
    /// Sets the largest read or write chunk.
    #[must_use]
    pub const fn with_max_chunk_bytes(mut self, bytes: usize) -> Self {
        self.max_chunk_bytes = bytes;
        self
    }
    /// Sets the staged-upload caps: per session and per owning device.
    #[must_use]
    pub const fn with_max_staged_uploads(mut self, per_session: usize, per_owner: usize) -> Self {
        self.max_staged_uploads = per_session;
        self.max_staged_per_owner = per_owner;
        self
    }
    /// Sets the largest spool before further output is dropped.
    #[must_use]
    pub const fn with_max_spool_bytes(mut self, bytes: u64) -> Self {
        self.max_spool_bytes = bytes;
        self
    }

    /// Returns the largest single blob or upload.
    pub const fn max_blob_bytes(&self) -> u64 {
        self.max_blob_bytes
    }
    /// Returns the per-session byte quota.
    pub const fn max_session_bytes(&self) -> u64 {
        self.max_session_bytes
    }
    /// Returns the largest read or write chunk.
    pub const fn max_chunk_bytes(&self) -> usize {
        self.max_chunk_bytes
    }
    /// Returns the staged-upload cap per session.
    pub const fn max_staged_uploads(&self) -> usize {
        self.max_staged_uploads
    }
    /// Returns the staged-upload cap per owning device.
    pub const fn max_staged_per_owner(&self) -> usize {
        self.max_staged_per_owner
    }
    /// Returns the spool size cap.
    pub const fn max_spool_bytes(&self) -> u64 {
        self.max_spool_bytes
    }
}

impl Default for FsLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}
