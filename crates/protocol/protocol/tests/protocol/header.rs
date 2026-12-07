use hn_code_protocol::*;

use crate::common::PostcardCodec;

const C2S: DecodeContext = DecodeContext {
    direction: Direction::ClientToServer,
    max_body: MAX_BODY,
};

fn ping_frame() -> Vec<u8> {
    let parts = FrameHeaderParts {
        flags: FrameFlags::empty(),
        corr: Corr(3),
        sub: SubId(0),
    };
    let body = Body::from(ClientBody::from(Ping { nonce: 9 }));
    PostcardCodec
        .encode(parts, &body, MAX_BODY)
        .expect("encode")
        .into_vec()
}

fn raw_frame(flags: u8, kind: u16, corr: u32, body: &[u8]) -> Vec<u8> {
    let header = FrameHeader {
        flags: FrameFlags::from_bits(flags),
        kind: Kind::new(kind),
        corr: Corr(corr),
        sub: SubId(0),
        len: u32::try_from(body.len()).expect("small body"),
    };
    let mut frame = header.to_bytes().to_vec();
    frame.extend_from_slice(body);
    frame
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

fn body_fault(frame: &[u8], context: DecodeContext) -> (FrameHeader, BodyFault) {
    match PostcardCodec
        .decode(frame, context)
        .expect("readable header")
    {
        Decoded::BodyError { header, reason } => (header, reason),
        other => panic!("expected a body error, got {other:?}"),
    }
}

#[test]
fn header_round_trips_as_sixteen_big_endian_bytes() {
    let header = FrameHeader {
        flags: FrameFlags::MUST_UNDERSTAND,
        kind: Kind::new(0x0102),
        corr: Corr(0x0304_0506),
        sub: SubId(0x0708_090A),
        len: 0x0B0C_0D0E,
    };
    let bytes = header.to_bytes();
    assert_eq!(bytes, [1, 2, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]);
    assert_eq!(FrameHeader::from_bytes(&bytes).expect("decode"), header);
}

#[test]
fn wrong_header_version_is_an_unreadable_header() {
    let mut frame = ping_frame();
    frame[0] = 2;
    assert_eq!(header_fault(&frame), HeaderFault::Version(2));
}

#[test]
fn truncated_header_is_an_unreadable_header() {
    assert_eq!(header_fault(&ping_frame()[..15]), HeaderFault::Truncated);
}

#[test]
fn length_mismatch_is_an_unreadable_header() {
    let mut longer = ping_frame();
    longer.push(0);
    assert_eq!(header_fault(&longer), HeaderFault::Length);
    let frame = ping_frame();
    assert_eq!(header_fault(&frame[..frame.len() - 1]), HeaderFault::Length);
}

#[test]
fn padding_must_be_flagged_and_zero() {
    let mut padded = raw_frame(0b01, 0x0004, 3, &[9]);
    padded.extend_from_slice(&[0, 0, 0]);
    assert!(matches!(
        PostcardCodec.decode(&padded, C2S).expect("header"),
        Decoded::Known { .. }
    ));
    let last = padded.len() - 1;
    padded[last] = 1;
    assert_eq!(header_fault(&padded), HeaderFault::Length);
}

#[test]
fn reserved_flags_keep_the_header_and_report_reserved_flags() {
    let frame = raw_frame(0b100, 0x0004, 3, &[9]);
    let (header, fault) = body_fault(&frame, C2S);
    assert_eq!(header.corr, Corr(3));
    assert_eq!(header.kind, Kind::PING);
    assert_eq!(fault, BodyFault::Frame(InvalidFrameReason::RESERVED_FLAGS));
}

#[test]
fn body_over_negotiated_max_body_is_oversize() {
    let unpaired = DecodeContext {
        direction: Direction::ClientToServer,
        max_body: UNPAIRED_MAX_BODY,
    };
    let frame = raw_frame(0, 0x0004, 3, &vec![0; UNPAIRED_MAX_BODY + 1]);
    let (_, fault) = body_fault(&frame, unpaired);
    assert_eq!(fault, BodyFault::Frame(InvalidFrameReason::OVERSIZE));
}

#[test]
fn body_over_max_body_is_a_length_fault() {
    let frame = raw_frame(0, 0x0004, 3, &vec![0; MAX_BODY + 1]);
    let (_, fault) = body_fault(&frame, C2S);
    assert_eq!(fault, BodyFault::Frame(InvalidFrameReason::LENGTH));
}

#[test]
fn trailing_body_bytes_are_reported_with_the_header() {
    let frame = raw_frame(0, 0x0004, 3, &[9, 0]);
    let (header, fault) = body_fault(&frame, C2S);
    assert_eq!(header.corr, Corr(3));
    assert_eq!(fault, BodyFault::Frame(InvalidFrameReason::TRAILING_BYTES));
    assert_eq!(
        fault.to_detail().code(),
        ErrorCode::INVALID_FRAME,
        "answered with invalid_frame"
    );
}

#[test]
fn malformed_body_is_a_body_decode_fault() {
    // A varint that never terminates.
    let frame = raw_frame(0, 0x0004, 3, &[0xFF; 11]);
    let (_, fault) = body_fault(&frame, C2S);
    assert_eq!(fault, BodyFault::Frame(InvalidFrameReason::BODY_DECODE));
}

#[test]
fn unknown_kind_is_kept_with_its_bytes_and_flags() {
    let frame = raw_frame(0b10, 0x7ABC, 5, &[1, 2, 3]);
    match PostcardCodec.decode(&frame, C2S).expect("header") {
        Decoded::Unknown { header, bytes } => {
            assert_eq!(header.kind, Kind::new(0x7ABC));
            assert!(header.flags.contains(FrameFlags::MUST_UNDERSTAND));
            assert_eq!(bytes.as_slice(), [1, 2, 3]);
        }
        other => panic!("expected unknown, got {other:?}"),
    }
}

#[test]
fn invalid_kind_codes_and_wrong_direction_are_unexpected_kinds() {
    for kind in [0x0000, 0xFFFF] {
        let (_, fault) = body_fault(&raw_frame(0, kind, 1, &[]), C2S);
        assert_eq!(fault, BodyFault::Frame(InvalidFrameReason::UNEXPECTED_KIND));
    }
    // A server-only kind received by the server.
    let (_, fault) = body_fault(&raw_frame(0, 0x0005, 1, &[9, 0]), C2S);
    assert_eq!(fault, BodyFault::Frame(InvalidFrameReason::UNEXPECTED_KIND));
}

#[test]
fn bound_violation_after_decode_is_an_invalid_request_fault() {
    let body = postcard::to_allocvec(&CreateInvite {
        label: String::new(),
        ttl_s: 10,
        idempotency_key: id_base_key(),
    })
    .expect("encode");
    let frame = raw_frame(0, 0x0103, 4, &body);
    let (_, fault) = body_fault(&frame, C2S);
    assert_eq!(
        fault,
        BodyFault::Invalid {
            field: "ttl_s",
            reason: BoundReason::OutOfRange
        }
    );
    match fault.to_detail() {
        ErrorDetail::InvalidRequest { field, reason } => {
            assert_eq!(field, "ttl_s");
            assert_eq!(reason, InvalidRequestReason::OUT_OF_RANGE);
        }
        other => panic!("unexpected detail {other:?}"),
    }
}

#[test]
fn encoding_rejects_bodies_over_the_negotiated_max_body() {
    let parts = FrameHeaderParts::default();
    let error = encode_frame(parts, Kind::PING, &[0; 100], 99).expect_err("oversize");
    assert_eq!(
        error.kind(),
        ErrorKind::Oversize {
            limit: 99,
            actual: 100
        }
    );
    let error = encode_frame(parts, Kind::PING, &vec![0; MAX_BODY + 1], usize::MAX)
        .expect_err("over the frame limit");
    assert_eq!(
        error.kind(),
        ErrorKind::Oversize {
            limit: MAX_BODY,
            actual: MAX_BODY + 1
        }
    );
}

#[test]
fn encoding_validates_before_serializing() {
    let body = Body::from(ClientBody::from(CreateInvite {
        label: "x".repeat(65),
        ttl_s: 60,
        idempotency_key: id_base_key(),
    }));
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

fn id_base_key() -> re_exports::IdempotencyKey {
    re_exports::IdempotencyKey::from_bytes([1; 16])
}
