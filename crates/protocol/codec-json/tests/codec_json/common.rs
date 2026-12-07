//! Frame builders and decode helpers.
use hn_code_codec_json::JsonCodec;
use protocol::*;

use crate::bodies::client_bodies;
use crate::server_bodies::server_bodies;

pub fn all_bodies() -> Vec<Body> {
    client_bodies()
        .into_iter()
        .map(Body::from)
        .chain(server_bodies().into_iter().map(Body::from))
        .collect()
}

/// A raw frame with an arbitrary header and body.
pub fn raw_frame(kind: Kind, flags: FrameFlags, corr: u32, sub: u32, body: &[u8]) -> Vec<u8> {
    let header = FrameHeader {
        flags,
        kind,
        corr: Corr(corr),
        sub: SubId(sub),
        len: u32::try_from(body.len()).expect("test body fits u32"),
    };
    let mut frame = header.to_bytes().to_vec();
    frame.extend_from_slice(body);
    frame
}

/// A request-shaped frame (`corr = 1`).
pub fn frame(kind: Kind, body: &[u8]) -> Vec<u8> {
    raw_frame(kind, FrameFlags::empty(), 1, 0, body)
}

pub fn decode(frame: &[u8], direction: Direction) -> Decoded {
    JsonCodec
        .decode(
            frame,
            DecodeContext {
                direction,
                max_body: MAX_BODY,
            },
        )
        .expect("header is readable")
}

pub fn client(frame: &[u8]) -> Decoded {
    decode(frame, Direction::ClientToServer)
}

/// The fault of a [`Decoded::BodyError`].
pub fn fault(decoded: Decoded) -> BodyFault {
    match decoded {
        Decoded::BodyError { reason, .. } => reason,
        other => panic!("expected a body error, got {other:?}"),
    }
}

pub fn frame_fault(reason: InvalidFrameReason) -> BodyFault {
    BodyFault::Frame(reason)
}
