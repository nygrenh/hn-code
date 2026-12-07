//! The postcard body codec of hn-code protocol v10 (S3-2 §1.4, §6).
//!
//! [`PostcardCodec`] implements [`protocol::Codec`] for every kind after
//! `Welcome`. Bootstrap kinds (`Hello`, `Welcome`, `Reject`) are always JSON:
//! this codec refuses to encode them and reports them as `unexpected_kind`.
//!
//! # Strictness
//!
//! Bodies are decoded strictly: a body must be the canonical postcard encoding
//! of its decoded value (re-encoding yields the same bytes, as
//! `hn_code_serde_base::decode_strict` checks for event records). Non-minimal
//! varints, unsorted map keys and other non-canonical forms are
//! `invalid_frame{body_decode}`; bytes after the value are
//! `invalid_frame{trailing_bytes}`. One value has exactly one encoding, so the
//! codec differential test and any future relay or hashing use of a body are
//! not malleable. Unknown kinds are never decoded and keep their raw bytes.
//!
//! Postcard itself is private; only this crate's frame API is public.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    codec_postcard_err {
        BootstrapKind { kind: protocol::Kind }
    }
);

pub use codec::{MAX_BLOB_CHUNK, PostcardCodec};

mod codec;

pub mod prelude;

pub mod re_exports;
