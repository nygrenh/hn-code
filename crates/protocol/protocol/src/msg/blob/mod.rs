//! Chunked blob reads and uploads (0x09xx, S3-2 §3.9).
//!
//! Chunk bounds here are the postcard maximum; the endpoint enforces the
//! connection's negotiated `max_blob_chunk` (S4 R-13).
use crate::prelude::*;

use id_base::{IdempotencyKey, SessionId, UploadId};
use serde::{Deserialize, Serialize};

use crate::types::{
    BlobRefW, End, MAX_BLOB_CHUNK_POSTCARD, MAX_FILE_NAME, MAX_MEDIA_TYPE, MAX_UPLOAD, Present,
    WireBytes, WireDigest,
};
use crate::validate::{BoundReason, bound, opt_text, range, text};

fn chunk(field: &'static str, data: &WireBytes, min: usize) -> Result<(), Error> {
    if data.len() < min {
        return Err(bound(field, BoundReason::TooShort));
    }
    if data.len() > MAX_BLOB_CHUNK_POSTCARD {
        return Err(bound(field, BoundReason::TooLong));
    }
    Ok(())
}

/// Reads a range of a session-referenced blob (0x0901).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadBlob {
    /// The session.
    pub session_id: SessionId,
    /// The blob.
    pub digest: WireDigest,
    /// Start offset.
    pub offset: u64,
    /// Length, 1..`max_blob_chunk`.
    pub len: u32,
}

impl Validate for ReadBlob {
    fn validate(&self) -> Result<(), Error> {
        range("len", self.len as usize, 1, MAX_BLOB_CHUNK_POSTCARD)
    }
}

/// One chunk of a blob (0x0902).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlobChunk {
    /// The blob.
    pub digest: WireDigest,
    /// Offset of `data`.
    pub offset: u64,
    /// Total blob size.
    pub total_size: u64,
    /// Bytes.
    pub data: WireBytes,
    /// Whether this is the last chunk.
    pub end: End,
}

impl Validate for BlobChunk {
    fn validate(&self) -> Result<(), Error> {
        chunk("data", &self.data, 0)
    }
}

/// Creates or resumes a staged upload (0x0903).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutBlobBegin {
    /// The session.
    pub session_id: SessionId,
    /// Size, 1..`max_upload`.
    pub size: u64,
    /// Expected SHA-256.
    pub digest: WireDigest,
    /// Media type, at most 128 bytes.
    pub media_type: String,
    /// File name hint, at most 255 bytes.
    pub name: Option<String>,
    /// Idempotency key; repeat it to resume.
    pub idempotency_key: IdempotencyKey,
}

impl Validate for PutBlobBegin {
    fn validate(&self) -> Result<(), Error> {
        range("size", self.size, 1, MAX_UPLOAD)?;
        text("media_type", &self.media_type, 0, MAX_MEDIA_TYPE)?;
        opt_text("name", self.name.as_deref(), 1, MAX_FILE_NAME)
    }
}

/// Upload state (0x0904).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutBlobReady {
    /// The upload.
    pub upload_id: UploadId,
    /// Bytes received so far.
    pub received: u64,
    /// Whether the digest is already a session blob.
    pub already_present: Present,
}

/// Uploads one chunk at `offset == received` (0x0905).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutBlobChunk {
    /// The upload.
    pub upload_id: UploadId,
    /// Offset of `data`.
    pub offset: u64,
    /// Bytes, 1..`max_blob_chunk`.
    pub data: WireBytes,
}

impl Validate for PutBlobChunk {
    fn validate(&self) -> Result<(), Error> {
        chunk("data", &self.data, 1)
    }
}

/// Chunk accepted (0x0906).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutBlobAck {
    /// The upload.
    pub upload_id: UploadId,
    /// Bytes received so far.
    pub received: u64,
}

/// Upload id only: finish and abort.
macro_rules! upload_op {
    ($($(#[$meta:meta])* $name:ident),+) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            /// The upload.
            pub upload_id: UploadId,
        }
    )+};
}

upload_op!(
    /// Verifies size and digest, then stores the blob (0x0907).
    PutBlobFinish,
    /// Discards a staged upload; idempotent (0x0909).
    PutBlobAbort,
    /// Answer to `PutBlobAbort` (0x090A).
    PutBlobAborted
);

/// The stored blob (0x0908).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlobStored {
    /// The blob.
    pub blob: BlobRefW,
}

impl Validate for BlobStored {
    fn validate(&self) -> Result<(), Error> {
        self.blob.validate()
    }
}

no_bounds!(
    PutBlobReady,
    PutBlobAck,
    PutBlobFinish,
    PutBlobAbort,
    PutBlobAborted
);

wire_body! {
    ReadBlob => READ_BLOB,
    BlobChunk => BLOB_CHUNK,
    PutBlobBegin => PUT_BLOB_BEGIN,
    PutBlobReady => PUT_BLOB_READY,
    PutBlobChunk => PUT_BLOB_CHUNK,
    PutBlobAck => PUT_BLOB_ACK,
    PutBlobFinish => PUT_BLOB_FINISH,
    BlobStored => BLOB_STORED,
    PutBlobAbort => PUT_BLOB_ABORT,
    PutBlobAborted => PUT_BLOB_ABORTED,
}
