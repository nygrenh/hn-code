//! Ports for per-session content-addressed blobs and staged uploads.
//!
//! [`BlobStore`] holds immutable blobs keyed by [`BlobDigest`]; [`UploadStage`]
//! stages chunked client uploads before they become blobs. Which digests a
//! session may read is decided by the session database, not by this crate.
#![forbid(unsafe_code)]

pub use digest::parse_blob_digest;
pub use integrity_base::BlobDigest;
pub use media::MediaType;
pub use store::{BlobEntry, BlobInfo, BlobRange, BlobStore, GcReport, GcRequest, PutExpect};
pub use upload::{BeginUpload, UploadStage, UploadState, UploadStatus};

error_base::define_error!(
    Error,
    ErrorKind,
    blobs_err {
        InvalidDigest,
        InvalidMediaType
    }
);

mod digest;
mod media;
mod store;
mod upload;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
