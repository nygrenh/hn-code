//! JSON codec for hn-code protocol v10 (S3-2 §1.4) and the bootstrap helpers.
//!
//! [`JsonCodec`] is the diagnostic body codec negotiated in `Welcome`. The
//! bootstrap kinds (`Hello`, `Welcome`, `Reject`) are always JSON, whatever
//! codec is negotiated; both peers use [`encode_hello`], [`decode_hello`],
//! [`encode_welcome`], [`encode_reject`] and [`decode_server_bootstrap`].
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    codec_json_err {
        Header { fault: protocol::HeaderFault },
        UnexpectedHeader,
        UnexpectedKind { kind: protocol::Kind },
        Oversize { limit: usize, actual: usize },
        Json { fault: JsonFault },
        Bound { field: &'static str, reason: protocol::BoundReason },
        Encode,
    }
);

pub use bootstrap::{
    ServerBootstrap, decode_hello, decode_server_bootstrap, encode_hello, encode_reject,
    encode_welcome, invalid_hello_reject,
};
pub use codec::JsonCodec;
pub use error::JsonFault;

mod bootstrap;
mod codec;
mod error;

pub mod prelude;

pub mod re_exports;
