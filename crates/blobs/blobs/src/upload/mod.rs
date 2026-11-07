use crate::prelude::*;

use std::time::Duration;

use base::BoxFuture;
use id_base::{DeviceId, IdempotencyKey, UploadId};
use time_base::Timestamp;

/// Lifecycle of a staged upload.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UploadState {
    /// Accepting chunks.
    Receiving,
    /// Verified and published as a blob; awaiting adoption or expiry.
    Complete,
}

/// Parameters of [`UploadStage::begin`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BeginUpload {
    /// Device that owns the upload.
    pub owner: DeviceId,
    /// Client key; repeating it resumes the same upload.
    pub key: IdempotencyKey,
    /// Id used when the upload is new.
    pub upload_id: UploadId,
    /// Declared content length.
    pub size: u64,
    /// Declared content digest.
    pub digest: BlobDigest,
    /// Declared media type.
    pub media_type: MediaType,
    /// Caller's current time.
    pub now: Timestamp,
}

/// Snapshot of a staged upload.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UploadStatus {
    /// Upload id.
    pub upload_id: UploadId,
    /// Owning device.
    pub owner: DeviceId,
    /// Client key the upload was begun with.
    pub key: IdempotencyKey,
    /// Declared content length.
    pub size: u64,
    /// Declared content digest.
    pub digest: BlobDigest,
    /// Declared media type.
    pub media_type: MediaType,
    /// Bytes received so far; the next chunk must start here.
    pub received: u64,
    /// Lifecycle state.
    pub state: UploadState,
    /// Time of the last accepted chunk, or of begin.
    pub last_chunk_at: Timestamp,
}

/// Open asynchronous staging area for chunked uploads.
///
/// Chunks are accepted strictly at the received offset and processed serially
/// per upload. Blocking work runs off the async workers, the caller owns
/// deadlines, and dropping a future stops the wait only. Implementations must
/// not panic on malformed input or filesystem failures.
pub trait UploadStage: Send + Sync {
    /// Adapter-owned semantic error type.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Creates an upload, or resumes the one begun with the same owner and key.
    ///
    /// # Errors
    /// Fails on a size above the upload cap, a quota or staged-upload limit, or
    /// a repeated key whose declaration differs. Nothing is staged on error.
    fn begin<'a>(
        &'a self,
        request: BeginUpload,
    ) -> BoxFuture<'a, Result<UploadStatus, Self::Error>>;

    /// Appends `data` at `offset`.
    ///
    /// A chunk below `received` with identical bytes is acknowledged without
    /// change.
    ///
    /// # Errors
    /// Fails on an unknown or foreign upload, a finished upload, an offset
    /// other than `received` (the error carries `received`), or data running
    /// past the declared size. Nothing is appended on error.
    fn chunk<'a>(
        &'a self,
        owner: DeviceId,
        upload_id: UploadId,
        offset: u64,
        data: Vec<u8>,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<UploadStatus, Self::Error>>;

    /// Returns the current state, so a reconnecting client can resume.
    ///
    /// # Errors
    /// Fails on an unknown or foreign upload.
    fn status<'a>(
        &'a self,
        owner: DeviceId,
        upload_id: UploadId,
    ) -> BoxFuture<'a, Result<UploadStatus, Self::Error>>;

    /// Verifies size and digest, publishes the blob and marks the upload complete.
    ///
    /// # Errors
    /// An incomplete upload fails and stays resumable. A size or digest
    /// mismatch fails and removes the staging. Idempotent on a complete upload.
    fn finish<'a>(
        &'a self,
        owner: DeviceId,
        upload_id: UploadId,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<BlobInfo, Self::Error>>;

    /// Removes the staging of an upload; idempotent for unknown uploads.
    ///
    /// # Errors
    /// Fails on an upload owned by another device or on filesystem failure.
    fn abort<'a>(
        &'a self,
        owner: DeviceId,
        upload_id: UploadId,
    ) -> BoxFuture<'a, Result<(), Self::Error>>;

    /// Lists every staged upload.
    ///
    /// # Errors
    /// Operational filesystem failures only. Unreadable staging is skipped.
    fn list<'a>(&'a self) -> BoxFuture<'a, Result<Vec<UploadStatus>, Self::Error>>;

    /// Removes staging idle for longer than `ttl` at `now`, plus unreadable
    /// staging, and returns the removed ids.
    ///
    /// # Errors
    /// Operational filesystem failures; removals before the failure stay.
    fn expire<'a>(
        &'a self,
        now: Timestamp,
        ttl: Duration,
    ) -> BoxFuture<'a, Result<Vec<UploadId>, Self::Error>>;
}
