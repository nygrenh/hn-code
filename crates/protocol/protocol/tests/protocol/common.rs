//! Test-only codecs built on the protocol's shared frame helpers.

use hn_code_protocol::{
    Body, BodyOutcome, Codec, DecodeContext, Decoded, Error, FrameBytes, FrameHeaderParts,
    InvalidFrameReason, Validate, decode_frame, encode_frame,
};

/// Postcard, as `hn-code-codec-postcard` will do it.
pub struct PostcardCodec;

impl Codec for PostcardCodec {
    fn encode(
        &self,
        parts: FrameHeaderParts,
        body: &Body,
        max_body: usize,
    ) -> Result<FrameBytes, Error> {
        body.validate()?;
        let bytes = postcard::to_allocvec(body).expect("postcard encodes every dto");
        encode_frame(parts, body.kind(), &bytes, max_body)
    }

    fn decode(&self, frame: &[u8], context: DecodeContext) -> Result<Decoded, Error> {
        decode_frame(frame, context, |kind, direction, bytes| -> BodyOutcome {
            let mut deserializer = postcard::Deserializer::from_bytes(bytes);
            let body = Body::deserialize_kind(kind, direction, &mut deserializer)
                .map_err(|_error| InvalidFrameReason::BODY_DECODE)?;
            let rest = deserializer
                .finalize()
                .map_err(|_error| InvalidFrameReason::BODY_DECODE)?;
            if !rest.is_empty() {
                return Err(InvalidFrameReason::TRAILING_BYTES);
            }
            Ok(body)
        })
    }
}

/// JSON body encoding, as `hn-code-codec-json` will do it.
pub fn json_body(body: &Body) -> Vec<u8> {
    serde_json::to_vec(body).expect("json encodes every dto")
}

/// Postcard body encoding.
pub fn postcard_body(body: &Body) -> Vec<u8> {
    postcard::to_allocvec(body).expect("postcard encodes every dto")
}
