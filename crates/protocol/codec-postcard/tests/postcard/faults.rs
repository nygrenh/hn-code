//! Negative paths: every fault keeps the header unless the header itself is
//! unreadable.
use hn_code_codec_postcard::PostcardCodec;
use hn_code_protocol::*;

use crate::common::{
    C2S, S2C, all_bodies, body_fault, context_for, encode, frame_fault, is_bootstrap, ping,
    raw_frame,
};

fn invite(ttl_s: u32, label: &str) -> CreateInvite {
    CreateInvite {
        label: label.to_owned(),
        ttl_s,
        idempotency_key: re_exports::IdempotencyKey::from_bytes([1; 16]),
    }
}

fn header_fault(frame: &[u8]) -> HeaderFault {
    match PostcardCodec
        .decode(frame, C2S)
        .map_err(|error| error.kind())
    {
        Err(ErrorKind::InvalidHeader { fault }) => fault,
        other => panic!("expected a header fault, got {other:?}"),
    }
}

#[test]
fn unknown_kind_is_skipped_with_its_bytes_and_flags_preserved() {
    for context in [C2S, S2C] {
        let frame = raw_frame(0b10, Kind::new(0x7ABC), 5, &[1, 2, 3, 0xFF]);
        match PostcardCodec.decode(&frame, context).expect("header") {
            Decoded::Unknown { header, bytes } => {
                assert_eq!(header.kind, Kind::new(0x7ABC));
                assert_eq!(header.corr, Corr(5));
                assert!(header.flags.contains(FrameFlags::MUST_UNDERSTAND));
                assert_eq!(bytes.as_slice(), [1, 2, 3, 0xFF]);
            }
            other => panic!("expected unknown, got {other:?}"),
        }
    }
}

#[test]
fn trailing_bytes_after_a_body_are_a_body_error_with_the_header() {
    let mut frame = encode(&ping(9), 3);
    frame.push(0);
    let len = u32::try_from(frame.len() - HEADER_LEN).expect("small");
    frame[12..16].copy_from_slice(&len.to_be_bytes());
    let (header, fault) = body_fault(&frame, C2S);
    assert_eq!(header.kind, Kind::PING);
    assert_eq!(header.corr, Corr(3));
    assert_eq!(fault, BodyFault::Frame(InvalidFrameReason::TRAILING_BYTES));
}

#[test]
fn non_canonical_varint_is_a_body_decode_error() {
    // `1` as a two-byte varint: postcard accepts it, canonical form does not.
    let overlong = [0x81, 0x00];
    assert_eq!(serde_base::decode::<u64>(&overlong).expect("lenient"), 1);
    let strict = serde_base::decode_strict::<u64>(&overlong).expect_err("non-canonical");
    assert_eq!(strict.kind(), serde_base::ErrorKind::NonCanonical);
    let frame = raw_frame(0, Kind::PING, 4, &overlong);
    let (header, fault) = body_fault(&frame, C2S);
    assert_eq!(header.corr, Corr(4));
    assert_eq!(fault, BodyFault::Frame(InvalidFrameReason::BODY_DECODE));
}

#[test]
fn malformed_and_truncated_bodies_are_body_decode_errors() {
    for body in [&[][..], &[0x80][..], &[0xFF; 11][..]] {
        let frame = raw_frame(0, Kind::PING, 1, body);
        assert_eq!(frame_fault(&frame, C2S), InvalidFrameReason::BODY_DECODE);
    }
    let invite = serde_base::encode(&invite(60, "x")).expect("postcard");
    let truncated = &invite[..invite.len() - 1];
    let frame = raw_frame(0, Kind::CREATE_INVITE, 1, truncated);
    assert_eq!(frame_fault(&frame, C2S), InvalidFrameReason::BODY_DECODE);
}

#[test]
fn a_body_error_leaves_the_codec_usable_for_the_next_frame() {
    let bad = raw_frame(0, Kind::PING, 1, &[0x80]);
    assert_eq!(frame_fault(&bad, C2S), InvalidFrameReason::BODY_DECODE);
    match PostcardCodec.decode(&encode(&ping(2), 2), C2S) {
        Ok(Decoded::Known { body, .. }) => assert_eq!(body, ping(2)),
        other => panic!("expected ping, got {other:?}"),
    }
}

#[test]
fn encoder_rejects_an_encoded_body_over_the_negotiated_max_body() {
    let error = PostcardCodec
        .encode(FrameHeaderParts::default(), &ping(u64::MAX), 9)
        .expect_err("ten-byte varint");
    assert_eq!(
        error.kind(),
        ErrorKind::Oversize {
            limit: 9,
            actual: 10
        }
    );
    // A maximal body that fits MAX_BODY still exceeds the unpaired limit.
    let big = all_bodies()
        .into_iter()
        .find(|body| serde_base::encode(body).expect("postcard").len() > UNPAIRED_MAX_BODY)
        .expect("a sample larger than the unpaired limit");
    let error = PostcardCodec
        .encode(FrameHeaderParts::default(), &big, UNPAIRED_MAX_BODY)
        .expect_err("over the unpaired limit");
    assert!(matches!(
        error.kind(),
        ErrorKind::Oversize {
            limit: UNPAIRED_MAX_BODY,
            ..
        }
    ));
}

#[test]
fn decoder_rejects_a_body_over_the_negotiated_or_frame_max_body() {
    let frame = encode(&ping(u64::MAX), 1);
    let unpaired = DecodeContext {
        direction: Direction::ClientToServer,
        max_body: 9,
    };
    assert_eq!(frame_fault(&frame, unpaired), InvalidFrameReason::OVERSIZE);
    let frame = raw_frame(0, Kind::PING, 1, &vec![0; MAX_BODY + 1]);
    let unlimited = DecodeContext {
        direction: Direction::ClientToServer,
        max_body: usize::MAX,
    };
    assert_eq!(frame_fault(&frame, unlimited), InvalidFrameReason::LENGTH);
}

#[test]
fn kind_received_in_the_wrong_direction_is_unexpected() {
    assert_eq!(
        frame_fault(&encode(&ping(1), 1), S2C),
        InvalidFrameReason::UNEXPECTED_KIND
    );
    let pong = serde_base::encode(&Pong {
        nonce: 1,
        server_time_ms: UnixMillis(0),
    })
    .expect("postcard");
    let frame = raw_frame(0, Kind::PONG, 1, &pong);
    assert_eq!(
        frame_fault(&frame, C2S),
        InvalidFrameReason::UNEXPECTED_KIND
    );
    for kind in [Kind::new(0x0000), Kind::new(0xFFFF)] {
        let frame = raw_frame(0, kind, 1, &[]);
        assert_eq!(
            frame_fault(&frame, C2S),
            InvalidFrameReason::UNEXPECTED_KIND
        );
    }
}

#[test]
fn encoder_validates_before_serializing() {
    let body = Body::from(ClientBody::from(invite(60, &"x".repeat(65))));
    let error = PostcardCodec
        .encode(FrameHeaderParts::default(), &body, MAX_BODY)
        .expect_err("label too long");
    assert_eq!(
        error.kind(),
        ErrorKind::Bound {
            field: "label",
            reason: BoundReason::TooLong
        }
    );
}

#[test]
fn canonical_body_out_of_bounds_is_an_invalid_request_fault() {
    let body = serde_base::encode(&invite(10, "")).expect("postcard");
    let frame = raw_frame(0, Kind::CREATE_INVITE, 4, &body);
    let (header, fault) = body_fault(&frame, C2S);
    assert_eq!(header.corr, Corr(4));
    assert_eq!(
        fault,
        BodyFault::Invalid {
            field: "ttl_s",
            reason: BoundReason::OutOfRange
        }
    );
}

#[test]
fn unreadable_header_is_the_only_connection_fatal_error() {
    let mut frame = encode(&ping(1), 1);
    frame[0] = 2;
    assert_eq!(header_fault(&frame), HeaderFault::Version(2));
    assert_eq!(
        header_fault(&frame[..HEADER_LEN - 1]),
        HeaderFault::Truncated
    );
    let mut frame = encode(&ping(1), 1);
    frame.push(0);
    assert_eq!(header_fault(&frame), HeaderFault::Length);
    let frame = raw_frame(0b100, Kind::PING, 1, &[1]);
    assert_eq!(frame_fault(&frame, C2S), InvalidFrameReason::RESERVED_FLAGS);
}

#[test]
fn mutated_or_truncated_sample_bodies_never_lose_the_header() {
    for body in all_bodies()
        .into_iter()
        .filter(|body| !is_bootstrap(body.kind()))
    {
        let bytes = serde_base::encode(&body).expect("postcard");
        let context = context_for(&body);
        let step = (bytes.len() / 16).max(1);
        for at in (0..bytes.len()).step_by(step) {
            let mut flipped = bytes.clone();
            flipped[at] ^= 0xA5;
            let frame = raw_frame(0, body.kind(), 1, &flipped);
            let decoded = PostcardCodec.decode(&frame, context).expect("header kept");
            assert!(!matches!(decoded, Decoded::Unknown { .. }));
            let frame = raw_frame(0, body.kind(), 1, &bytes[..at]);
            match PostcardCodec.decode(&frame, context).expect("header kept") {
                Decoded::BodyError { header, .. } => assert_eq!(header.kind, body.kind()),
                other => panic!("truncated {:?} decoded: {other:?}", body.kind()),
            }
        }
    }
}
