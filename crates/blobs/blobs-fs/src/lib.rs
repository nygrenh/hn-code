//! Filesystem adapter for per-session blobs, upload staging and output spools.
//!
//! One [`FileBlobStore`] is rooted at a session directory and owns
//! `blobs/`, `uploads/` and `logs/` inside it. Every path is derived from a
//! typed id (digest, upload id, spool key), never from caller text, so a path
//! cannot leave the session directory. All synchronous filesystem work runs on
//! the injected [`runtime_base::BlockingPool`].
#![forbid(unsafe_code)]

pub use limits::FsLimits;
pub use spool::{Spool, SpoolKey};
pub use store::FileBlobStore;
pub use upload::FileUploadStage;

error_base::define_error!(
    Error,
    ErrorKind,
    blobs_fs_err {
        InvalidRoot,
        InvalidRequest,
        TooLarge,
        QuotaExceeded,
        NotFound,
        Corrupt,
        DigestMismatch,
        SizeMismatch,
        Incomplete,
        OffsetMismatch { received: u64 },
        Busy,
        Conflict,
        Io,
        Internal
    }
);

mod fsops;
mod layout;
mod limits;
mod shared;
mod spool;
mod store;
mod upload;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
