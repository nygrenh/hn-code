//! hn-code wire protocol v10: frame header, kind registry and message DTOs.
//!
//! Every app frame is a 16-byte big-endian [`FrameHeader`] followed by a body.
//! Bootstrap kinds (`Hello`, `Welcome`, `Reject`) are always JSON; every other
//! kind uses the negotiated codec (postcard or JSON). This crate owns the DTOs,
//! their bounds ([`Validate`]), the [`Codec`] trait and shared frame helpers;
//! the codec crates own the actual encodings.
//!
//! Direct Serde use of these DTOs is a format adapter, not an untrusted frame
//! boundary: decode untrusted frames through a [`Codec`], which checks the
//! header, size and [`Validate`] bounds.
//!
//! Every type here is a passive wire DTO with public fields (S3-2 §3); domain
//! and storage types never appear and conversions live in the endpoint and
//! client-state crates.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    protocol_err {
        InvalidHeader { fault: HeaderFault },
        Bound { field: &'static str, reason: BoundReason },
        InvalidBody,
        Oversize { limit: usize, actual: usize },
        Encode
    }
);

pub use body::{Body, ClientBody, ServerBody, WireBody};
pub use bootstrap::{
    BootstrapExt, Capability, ClientInfo, CodecName, DEFAULT_IDLE_MS, Hello, LimitsW, MAX_HELLO,
    MAX_IDLE_MS, MAX_WELCOME, MIN_IDLE_MS, ProtocolRange, Reject, RejectCode, RejectReason,
    Welcome, WelcomeDevice, WelcomeMaster, WireCodec,
};
pub use codec::{
    BodyFault, BodyOutcome, Codec, DecodeContext, Decoded, FrameBytes, FrameHeaderParts,
    decode_frame, encode_frame,
};
pub use event::{MAX_EVENT_BYTES, WireEvent};
pub use header::{
    Corr, FrameFlags, FrameHeader, HEADER_LEN, HEADER_VERSION, HeaderFault, MAX_BODY,
    MAX_PLAINTEXT, SubId, UNPAIRED_MAX_BODY, split_frame,
};
pub use kind::registry::{KINDS, RESERVED_KINDS};
pub use kind::{Direction, FrameFit, Kind, KindClass, KindDirection, KindInfo, PushClass};
pub use msg::approval::*;
pub use msg::blob::*;
pub use msg::catalog::*;
pub use msg::choice::*;
pub use msg::connection::*;
pub use msg::delta::*;
pub use msg::environment::*;
pub use msg::error::*;
pub use msg::models::*;
pub use msg::pairing::*;
pub use msg::plan::*;
pub use msg::profile::*;
pub use msg::push::*;
pub use msg::queue::*;
pub use msg::scratch::*;
pub use msg::script::*;
pub use msg::subscribe::*;
pub use msg::usage::*;
pub use msg::work::*;
pub use secret::{InviteUri, MAX_INVITE_URI, MAX_SECRET, PairingCode, WriteOnlySecret};
pub use size::{check_frame_fit, json_fit_suffix, json_string_len, json_string_worst_case};
pub use types::*;
pub use validate::{BoundReason, Validate};

/// The protocol version this crate speaks (D0: no ranges, `min = max = 10`).
pub const PROTOCOL_VERSION: u16 = 10;

// Declared first so its macros are in textual scope for every module.
#[macro_use]
mod macros;

mod body;
mod bootstrap;
mod codec;
mod event;
mod header;
mod kind;
mod msg;
mod secret;
mod size;
mod types;
mod validate;

pub mod prelude;

pub mod re_exports;

#[cfg(feature = "test-support")]
pub mod test_support;
