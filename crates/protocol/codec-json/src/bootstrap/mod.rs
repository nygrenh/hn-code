//! Bootstrap frames (S3-2 §2): `Hello`, `Welcome` and `Reject`, always JSON.
//!
//! Frames carry `corr = 0`, `sub = 0` and no reserved flags. Unknown JSON
//! fields are ignored; a missing field, malformed JSON, an oversize body or a
//! bounds failure is an error, which the master answers with
//! [`invalid_hello_reject`].
use crate::prelude::*;

use protocol::{
    Corr, FrameBytes, FrameHeaderParts, Hello, Kind, MAX_HELLO, MAX_WELCOME, Reject, RejectReason,
    SubId, Welcome, WireBody, encode_frame, split_frame,
};

use crate::error::{from_protocol, json_error};

const MAX_REJECT_MESSAGE: usize = 256;

/// The master's answer to `Hello`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ServerBootstrap {
    /// The connection is accepted.
    Welcome(Welcome),
    /// The connection is refused and will close.
    Reject(Reject),
}

/// Encodes the client's `Hello` frame.
///
/// # Errors
///
/// Returns [`ErrorKind::Bound`] when `hello` fails [`Validate`](protocol::Validate),
/// [`ErrorKind::Encode`] when serialization fails and [`ErrorKind::Oversize`]
/// when the JSON body exceeds [`MAX_HELLO`].
///
/// # Panics
///
/// Never panics.
pub fn encode_hello(hello: &Hello) -> Result<FrameBytes, Error> {
    encode(hello, MAX_HELLO)
}

/// Encodes the master's `Welcome` frame.
///
/// # Errors
///
/// As [`encode_hello`], with the cap [`MAX_WELCOME`].
///
/// # Panics
///
/// Never panics.
pub fn encode_welcome(welcome: &Welcome) -> Result<FrameBytes, Error> {
    encode(welcome, MAX_WELCOME)
}

/// Encodes the master's `Reject` frame.
///
/// # Errors
///
/// As [`encode_hello`], with the cap [`MAX_WELCOME`].
///
/// # Panics
///
/// Never panics.
pub fn encode_reject(reject: &Reject) -> Result<FrameBytes, Error> {
    encode(reject, MAX_WELCOME)
}

/// Decodes the client's first frame, which must be `Hello`.
///
/// # Errors
///
/// Every error means `Reject{invalid_hello}` ([`invalid_hello_reject`]):
/// [`ErrorKind::Header`] for an unreadable header,
/// [`ErrorKind::UnexpectedHeader`] for non-zero `corr`/`sub` or reserved
/// flags, [`ErrorKind::UnexpectedKind`] for another kind,
/// [`ErrorKind::Oversize`] for a body over [`MAX_HELLO`], [`ErrorKind::Json`]
/// for malformed JSON or a missing or mistyped field, and
/// [`ErrorKind::Bound`] for a bounds failure.
///
/// # Panics
///
/// Never panics.
pub fn decode_hello(frame: &[u8]) -> Result<Hello, Error> {
    let (kind, body) = split(frame)?;
    if kind != Hello::KIND {
        return Err(unexpected_kind(kind));
    }
    parse(body, MAX_HELLO)
}

/// Decodes the master's answer to `Hello`: `Welcome` or `Reject`.
///
/// # Errors
///
/// As [`decode_hello`], with the cap [`MAX_WELCOME`]. The client closes the
/// connection on any error.
///
/// # Panics
///
/// Never panics.
pub fn decode_server_bootstrap(frame: &[u8]) -> Result<ServerBootstrap, Error> {
    let (kind, body) = split(frame)?;
    if kind == Welcome::KIND {
        parse(body, MAX_WELCOME).map(ServerBootstrap::Welcome)
    } else if kind == Reject::KIND {
        parse(body, MAX_WELCOME).map(ServerBootstrap::Reject)
    } else {
        Err(unexpected_kind(kind))
    }
}

/// The `Reject{invalid_hello}` a master sends for a [`decode_hello`] error.
///
/// The message is the error's safe text, trimmed to the `Reject` cap; it
/// never contains peer input.
pub fn invalid_hello_reject(error: &Error) -> Reject {
    let message = error.message();
    let mut end = message.len().min(MAX_REJECT_MESSAGE);
    while !message.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    Reject {
        code: RejectReason::InvalidHello.into(),
        message: message.get(..end).unwrap_or_default().to_owned(),
        retry_after_ms: None,
        supported: None,
        codecs: None,
        master_id: None,
    }
}

fn encode<T: WireBody>(body: &T, cap: usize) -> Result<FrameBytes, Error> {
    body.validate().map_err(from_protocol)?;
    let bytes = serde_json::to_vec(body)
        .map_err(|error| codec_json_err!(Encode, "bootstrap body encoding failed", error))?;
    check_cap(bytes.len(), cap)?;
    encode_frame(FrameHeaderParts::default(), T::KIND, &bytes, cap).map_err(from_protocol)
}

fn split(frame: &[u8]) -> Result<(Kind, &[u8]), Error> {
    let (header, body) = split_frame(frame).map_err(from_protocol)?;
    if header.flags.has_reserved() || header.corr != Corr(0) || header.sub != SubId(0) {
        return Err(codec_json_err!(
            UnexpectedHeader,
            "bootstrap frame header has non-zero routing fields or reserved flags"
        ));
    }
    Ok((header.kind, body))
}

fn parse<T: WireBody>(body: &[u8], cap: usize) -> Result<T, Error> {
    check_cap(body.len(), cap)?;
    let mut deserializer = serde_json::Deserializer::from_slice(body);
    let value = T::deserialize(&mut deserializer).map_err(json_error)?;
    deserializer.end().map_err(json_error)?;
    value.validate().map_err(from_protocol)?;
    Ok(value)
}

fn check_cap(len: usize, cap: usize) -> Result<(), Error> {
    if len > cap {
        return Err(codec_json_err!(
            Oversize {
                limit: cap,
                actual: len
            },
            "bootstrap body is too large"
        ));
    }
    Ok(())
}

fn unexpected_kind(kind: Kind) -> Error {
    codec_json_err!(UnexpectedKind { kind }, "unexpected bootstrap frame kind")
}
