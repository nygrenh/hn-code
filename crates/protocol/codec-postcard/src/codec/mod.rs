//! [`PostcardCodec`]: header via the protocol frame helpers, body as
//! canonical postcard.
use crate::prelude::*;

use protocol::{
    Body, BodyOutcome, Codec, DecodeContext, Decoded, Direction, FrameBytes, FrameHeaderParts,
    InvalidFrameReason, KindClass, MAX_BLOB_CHUNK_POSTCARD, Validate, decode_frame, encode_frame,
};

/// Largest blob chunk (`max_blob_chunk`) a postcard connection negotiates
/// (S4 R-13).
pub const MAX_BLOB_CHUNK: usize = MAX_BLOB_CHUNK_POSTCARD;

/// The postcard codec. Stateless; one value may serve every connection.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PostcardCodec;

impl Codec for PostcardCodec {
    /// Validates `body`, encodes it as postcard and prepends the header.
    ///
    /// Frame fit is checked on the encoded bytes against `max_body` and
    /// [`protocol::MAX_BODY`]. Nothing is returned on error.
    ///
    /// # Errors
    ///
    /// Returns [`protocol::ErrorKind::Bound`] when the body fails
    /// [`Validate`], [`protocol::ErrorKind::Encode`] for a bootstrap kind
    /// (always JSON) or a serialization failure, and
    /// [`protocol::ErrorKind::Oversize`] when the encoded body does not fit.
    fn encode(
        &self,
        parts: FrameHeaderParts,
        body: &Body,
        max_body: usize,
    ) -> Result<FrameBytes, protocol::Error> {
        let kind = body.kind();
        if is_bootstrap(kind) {
            return Err(error_base::translate(
                codec_postcard_err!(BootstrapKind { kind }, "bootstrap kinds are always json"),
                protocol::ErrorKind::Encode,
                "postcard cannot encode a bootstrap kind",
            ));
        }
        body.validate()?;
        let bytes = serde_base::encode(body).map_err(|error| {
            error_base::translate(
                error,
                protocol::ErrorKind::Encode,
                "failed to encode postcard body",
            )
        })?;
        encode_frame(parts, kind, &bytes, max_body)
    }

    /// Decodes one whole frame; see the crate docs for body strictness.
    ///
    /// # Errors
    ///
    /// Returns [`protocol::ErrorKind::InvalidHeader`] only when the header is
    /// unreadable; the caller closes the connection. Body faults, including
    /// bootstrap kinds, are [`Decoded::BodyError`] with the header kept.
    fn decode(&self, frame: &[u8], context: DecodeContext) -> Result<Decoded, protocol::Error> {
        decode_frame(frame, context, decode_body)
    }
}

fn is_bootstrap(kind: protocol::Kind) -> bool {
    kind.info()
        .is_some_and(|info| info.class == KindClass::Bootstrap)
}

/// Decoding step for one body of a known kind and direction.
struct BodyStep {
    kind: protocol::Kind,
    direction: Direction,
}

impl<'a> serde_base::DecodeWith<'a> for BodyStep {
    type Output = Option<Body>;

    fn decode<D>(self, deserializer: D) -> Result<Option<Body>, D::Error>
    where
        D: serde::Deserializer<'a>,
    {
        Body::deserialize_kind(self.kind, self.direction, deserializer)
    }
}

fn decode_body(kind: protocol::Kind, direction: Direction, bytes: &[u8]) -> BodyOutcome {
    if is_bootstrap(kind) {
        return Err(InvalidFrameReason::UNEXPECTED_KIND);
    }
    let (decoded, rest) = serde_base::decode_with(bytes, BodyStep { kind, direction })
        .map_err(|_error| InvalidFrameReason::BODY_DECODE)?;
    let Some(body) = decoded else {
        return Ok(None);
    };
    if rest != 0 {
        return Err(InvalidFrameReason::TRAILING_BYTES);
    }
    // Canonical form: the value must re-encode to exactly the received bytes.
    match serde_base::encode(&body) {
        Ok(canonical) if canonical == bytes => Ok(Some(body)),
        _ => Err(InvalidFrameReason::BODY_DECODE),
    }
}
