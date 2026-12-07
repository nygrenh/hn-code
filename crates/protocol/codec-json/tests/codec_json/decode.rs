//! Decode negatives: every failure after a readable header is a typed
//! `Decoded::BodyError` or `Decoded::Unknown`.
use hn_code_codec_json::JsonCodec;
use protocol::re_exports::*;
use protocol::*;

use crate::common::{client, decode, fault, frame, frame_fault, raw_frame};

fn ping() -> Vec<u8> {
    frame(Ping::KIND, br#"{"nonce":5}"#)
}

#[test]
fn a_valid_request_decodes_with_its_header() {
    match client(&ping()) {
        Decoded::Known { header, body } => {
            assert_eq!(header.corr, Corr(1));
            assert_eq!(body, Body::from(ClientBody::from(Ping { nonce: 5 })));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn malformed_json_is_body_decode() {
    let decoded = client(&frame(Ping::KIND, br#"{"nonce":"#));
    assert_eq!(fault(decoded), frame_fault(InvalidFrameReason::BODY_DECODE));
}

#[test]
fn a_missing_field_is_body_decode() {
    let decoded = client(&frame(Ping::KIND, b"{}"));
    assert_eq!(fault(decoded), frame_fault(InvalidFrameReason::BODY_DECODE));
}

#[test]
fn a_wrongly_typed_field_is_body_decode() {
    let decoded = client(&frame(Ping::KIND, br#"{"nonce":-1}"#));
    assert_eq!(fault(decoded), frame_fault(InvalidFrameReason::BODY_DECODE));
}

#[test]
fn an_unknown_field_is_body_decode() {
    let decoded = client(&frame(Ping::KIND, br#"{"nonce":5,"extra":1}"#));
    assert_eq!(fault(decoded), frame_fault(InvalidFrameReason::BODY_DECODE));
}

#[test]
fn an_absent_option_field_is_body_decode() {
    // Postcard cannot omit a field, so neither can canonical JSON.
    let decoded = client(&frame(Goodbye::KIND, br#"{"reason":1,"message":"bye"}"#));
    assert_eq!(fault(decoded), frame_fault(InvalidFrameReason::BODY_DECODE));
    let decoded = client(&frame(
        Goodbye::KIND,
        br#"{"reason":1,"message":"bye","retry_after_ms":null}"#,
    ));
    assert!(matches!(decoded, Decoded::Known { .. }), "{decoded:?}");
}

#[test]
fn uppercase_hex_digest_is_body_decode() {
    let body = ClientBody::from(ReadBlob {
        session_id: SessionId::from_bytes([1; 16]),
        digest: WireDigest::from_bytes([0xAB; 32]),
        offset: 0,
        len: 1,
    });
    let json = serde_json::to_string(&body).expect("json");
    let upper = json.replace("ab", "AB");
    let decoded = client(&frame(ReadBlob::KIND, upper.as_bytes()));
    assert_eq!(fault(decoded), frame_fault(InvalidFrameReason::BODY_DECODE));
}

#[test]
fn trailing_characters_are_trailing_bytes() {
    let decoded = client(&frame(Ping::KIND, br#"{"nonce":5} {}"#));
    assert_eq!(
        fault(decoded),
        frame_fault(InvalidFrameReason::TRAILING_BYTES)
    );
}

#[test]
fn a_server_kind_sent_by_a_client_is_unexpected_kind() {
    let decoded = client(&frame(Pong::KIND, br#"{"nonce":5,"server_time_ms":0}"#));
    assert_eq!(
        fault(decoded),
        frame_fault(InvalidFrameReason::UNEXPECTED_KIND)
    );
}

#[test]
fn a_client_kind_received_by_a_client_is_unexpected_kind() {
    let decoded = decode(&ping(), Direction::ServerToClient);
    assert_eq!(
        fault(decoded),
        frame_fault(InvalidFrameReason::UNEXPECTED_KIND)
    );
}

#[test]
fn an_unknown_kind_is_preserved_with_its_raw_body() {
    let body = br#"{"future":true}"#;
    let raw = raw_frame(Kind::new(0x7F01), FrameFlags::MUST_UNDERSTAND, 3, 4, body);
    match client(&raw) {
        Decoded::Unknown { header, bytes } => {
            assert_eq!(header.kind, Kind::new(0x7F01));
            assert!(header.flags.contains(FrameFlags::MUST_UNDERSTAND));
            assert_eq!((header.corr, header.sub), (Corr(3), SubId(4)));
            assert_eq!(bytes.as_slice(), body);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_bounds_failure_after_decode_is_invalid_request() {
    let goodbye = ClientBody::from(Goodbye {
        reason: GoodbyeReason::new(1),
        message: "a".repeat(257),
        retry_after_ms: None,
    });
    let json = serde_json::to_vec(&goodbye).expect("direct serde skips validation");
    let decoded = client(&frame(Goodbye::KIND, &json));
    assert_eq!(
        fault(decoded),
        BodyFault::Invalid {
            field: "message",
            reason: BoundReason::TooLong
        }
    );
}

#[test]
fn a_body_over_the_negotiated_max_body_is_oversize() {
    let decoded = JsonCodec
        .decode(
            &ping(),
            DecodeContext {
                direction: Direction::ClientToServer,
                max_body: 4,
            },
        )
        .expect("header is readable");
    assert_eq!(fault(decoded), frame_fault(InvalidFrameReason::OVERSIZE));
}

#[test]
fn reserved_flags_are_reported_with_the_header() {
    let raw = raw_frame(
        Ping::KIND,
        FrameFlags::from_bits(0x80),
        9,
        0,
        br#"{"nonce":5}"#,
    );
    match client(&raw) {
        Decoded::BodyError { header, reason } => {
            assert_eq!(header.corr, Corr(9));
            assert_eq!(reason, frame_fault(InvalidFrameReason::RESERVED_FLAGS));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_unreadable_header_is_the_only_hard_error() {
    let truncated = JsonCodec.decode(
        &[1, 0, 0],
        DecodeContext {
            direction: Direction::ClientToServer,
            max_body: MAX_BODY,
        },
    );
    assert!(matches!(
        truncated.map_err(|error| error.kind()),
        Err(ErrorKind::InvalidHeader {
            fault: HeaderFault::Truncated
        })
    ));
    let mut wrong_len = ping();
    wrong_len.push(b' ');
    let mismatch = JsonCodec.decode(
        &wrong_len,
        DecodeContext {
            direction: Direction::ClientToServer,
            max_body: MAX_BODY,
        },
    );
    assert!(matches!(
        mismatch.map_err(|error| error.kind()),
        Err(ErrorKind::InvalidHeader {
            fault: HeaderFault::Length
        })
    ));
}

#[test]
fn encode_runs_validate_first() {
    let body = Body::from(ClientBody::from(Goodbye {
        reason: GoodbyeReason::new(1),
        message: "a".repeat(257),
        retry_after_ms: None,
    }));
    let error = JsonCodec
        .encode(FrameHeaderParts::default(), &body, MAX_BODY)
        .expect_err("invalid");
    assert_eq!(
        error.kind(),
        ErrorKind::Bound {
            field: "message",
            reason: BoundReason::TooLong
        }
    );
}

#[test]
fn bootstrap_kinds_through_the_codec_ignore_unknown_fields() {
    let hello = crate::samples::hello();
    let mut value = serde_json::to_value(&hello).expect("json");
    value
        .as_object_mut()
        .expect("object")
        .insert("future".to_owned(), serde_json::Value::Bool(true));
    let json = serde_json::to_vec(&value).expect("json");
    match client(&raw_frame(Hello::KIND, FrameFlags::empty(), 0, 0, &json)) {
        Decoded::Known { body, .. } => {
            assert_eq!(body, Body::from(ClientBody::from(hello)));
        }
        other => panic!("{other:?}"),
    }
}
