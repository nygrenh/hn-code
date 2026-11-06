//! [`JsonCodec`]: the negotiated JSON body codec.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module defines `JsonCodec` itself"
)]
use crate::prelude::*;

use protocol::{
    Body, BodyOutcome, Codec, DecodeContext, Decoded, Direction, FrameBytes, FrameHeaderParts,
    Hello, InvalidFrameReason, Kind, Reject, Validate, Welcome, WireBody, decode_frame,
    encode_frame,
};
use serde_json::Value;

use crate::error::encode_failure;

/// The JSON body codec (diagnostic; postcard is primary).
///
/// Encoding runs [`Validate`], serializes, then checks frame fit on the
/// encoded bytes, so an escape-heavy body that is within its decoded bounds
/// can still fail with `Oversize` (S4 R-14).
///
/// Decoding requires a non-bootstrap body to be the canonical encoding of the
/// value it decodes to: unknown fields, absent `Option` fields and other
/// non-canonical forms are `invalid_frame{body_decode}`, matching what
/// postcard can carry. Bootstrap kinds ignore unknown fields (S3-2 §6.2);
/// use the crate's bootstrap helpers for their size caps.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct JsonCodec;

impl Codec for JsonCodec {
    /// Encodes `body` as a JSON frame.
    ///
    /// # Errors
    ///
    /// Returns [`protocol::ErrorKind::Bound`] when `body` fails [`Validate`],
    /// [`protocol::ErrorKind::Encode`] when serialization fails, and
    /// [`protocol::ErrorKind::Oversize`] when the encoded body exceeds
    /// `max_body` or [`protocol::MAX_BODY`]. Nothing is emitted on error.
    ///
    /// # Panics
    ///
    /// Never panics.
    fn encode(
        &self,
        parts: FrameHeaderParts,
        body: &Body,
        max_body: usize,
    ) -> Result<FrameBytes, protocol::Error> {
        body.validate()?;
        let bytes = serde_json::to_vec(body).map_err(encode_failure)?;
        encode_frame(parts, body.kind(), &bytes, max_body)
    }

    /// Decodes one JSON frame.
    ///
    /// # Errors
    ///
    /// Returns [`protocol::ErrorKind::InvalidHeader`] only when the header is
    /// unreadable. Malformed JSON, unknown fields or a wrong shape are
    /// `body_decode`, characters after the body are `trailing_bytes`, and a
    /// bounds failure is `BodyFault::Invalid`, all as [`Decoded::BodyError`].
    ///
    /// # Panics
    ///
    /// Never panics.
    fn decode(&self, frame: &[u8], context: DecodeContext) -> Result<Decoded, protocol::Error> {
        decode_frame(frame, context, decode_body)
    }
}

fn decode_body(kind: Kind, direction: Direction, bytes: &[u8]) -> BodyOutcome {
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let Some(body) = Body::deserialize_kind(kind, direction, &mut deserializer)
        .map_err(|_error| InvalidFrameReason::BODY_DECODE)?
    else {
        return Ok(None);
    };
    deserializer
        .end()
        .map_err(|_error| InvalidFrameReason::TRAILING_BYTES)?;
    if !is_bootstrap(kind) && !is_canonical(&body, bytes) {
        return Err(InvalidFrameReason::BODY_DECODE);
    }
    Ok(Some(body))
}

fn is_bootstrap(kind: Kind) -> bool {
    kind == Hello::KIND || kind == Welcome::KIND || kind == Reject::KIND
}

// Re-encoding must reproduce the input: rejects unknown fields like postcard.
fn is_canonical(body: &Body, bytes: &[u8]) -> bool {
    match (
        serde_json::from_slice::<Value>(bytes),
        serde_json::to_value(body),
    ) {
        (Ok(input), Ok(canonical)) => input == canonical,
        _ => false,
    }
}
