//! Frame builders and decode helpers.
use hn_code_codec_postcard::PostcardCodec;
use hn_code_protocol::*;

use crate::bodies::client_bodies;
use crate::server_bodies::server_bodies;

pub const C2S: DecodeContext = DecodeContext {
    direction: Direction::ClientToServer,
    max_body: MAX_BODY,
};

pub const S2C: DecodeContext = DecodeContext {
    direction: Direction::ServerToClient,
    max_body: MAX_BODY,
};

/// One maximal body per kind and direction, bootstrap kinds included.
pub fn all_bodies() -> Vec<Body> {
    client_bodies()
        .into_iter()
        .map(Body::from)
        .chain(server_bodies().into_iter().map(Body::from))
        .collect()
}

pub fn is_bootstrap(kind: Kind) -> bool {
    kind.info()
        .is_some_and(|info| info.class == KindClass::Bootstrap)
}

pub fn context_for(body: &Body) -> DecodeContext {
    DecodeContext {
        direction: body.direction(),
        max_body: MAX_BODY,
    }
}

pub fn raw_frame(flags: u8, kind: Kind, corr: u32, body: &[u8]) -> Vec<u8> {
    let header = FrameHeader {
        flags: FrameFlags::from_bits(flags),
        kind,
        corr: Corr(corr),
        sub: SubId(0),
        len: u32::try_from(body.len()).expect("test body fits u32"),
    };
    let mut frame = header.to_bytes().to_vec();
    frame.extend_from_slice(body);
    frame
}

pub fn ping(nonce: u64) -> Body {
    Body::from(ClientBody::from(Ping { nonce }))
}

pub fn encode(body: &Body, corr: u32) -> Vec<u8> {
    let parts = FrameHeaderParts {
        flags: FrameFlags::empty(),
        corr: Corr(corr),
        sub: SubId(0),
    };
    PostcardCodec
        .encode(parts, body, MAX_BODY)
        .expect("encode")
        .into_vec()
}

pub fn body_fault(frame: &[u8], context: DecodeContext) -> (FrameHeader, BodyFault) {
    match PostcardCodec
        .decode(frame, context)
        .expect("readable header")
    {
        Decoded::BodyError { header, reason } => (header, reason),
        other => panic!("expected a body error, got {other:?}"),
    }
}

pub fn frame_fault(frame: &[u8], context: DecodeContext) -> InvalidFrameReason {
    match body_fault(frame, context) {
        (_, BodyFault::Frame(reason)) => reason,
        (_, other) => panic!("expected a frame fault, got {other:?}"),
    }
}
