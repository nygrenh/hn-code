//! Bootstrap helpers (S3-2 §2): round trips, caps and typed errors that the
//! master turns into `Reject{invalid_hello}`.
use hn_code_codec_json::{
    ErrorKind, JsonFault, ServerBootstrap, decode_hello, decode_server_bootstrap, encode_hello,
    encode_reject, encode_welcome, invalid_hello_reject,
};
use protocol::re_exports::*;
use protocol::*;

use crate::common::raw_frame;
use crate::samples::{hello, reject, welcome};

fn hello_frame(body: &[u8]) -> Vec<u8> {
    raw_frame(Hello::KIND, FrameFlags::empty(), 0, 0, body)
}

fn hello_value() -> serde_json::Value {
    serde_json::to_value(hello()).expect("json")
}

fn hello_error(frame: &[u8]) -> ErrorKind {
    decode_hello(frame).expect_err("invalid hello").kind()
}

#[test]
fn maximal_bootstrap_bodies_round_trip() {
    let frame = encode_hello(&hello()).expect("hello");
    assert_eq!(decode_hello(frame.as_slice()).expect("hello"), hello());
    let header = split_frame(frame.as_slice()).expect("header").0;
    assert_eq!((header.corr, header.sub), (Corr(0), SubId(0)));

    let frame = encode_welcome(&welcome()).expect("welcome");
    assert_eq!(
        decode_server_bootstrap(frame.as_slice()).expect("welcome"),
        ServerBootstrap::Welcome(welcome())
    );
    let frame = encode_reject(&reject()).expect("reject");
    assert_eq!(
        decode_server_bootstrap(frame.as_slice()).expect("reject"),
        ServerBootstrap::Reject(reject())
    );
}

#[test]
fn bootstrap_frames_are_json_whatever_codec_is_negotiated() {
    let frame = encode_welcome(&welcome()).expect("welcome");
    let (_, body) = split_frame(frame.as_slice()).expect("header");
    let parsed: serde_json::Value = serde_json::from_slice(body).expect("json body");
    assert_eq!(parsed["codec"], "postcard");
}

#[test]
fn hello_unknown_fields_are_ignored() {
    let mut value = hello_value();
    let object = value.as_object_mut().expect("object");
    object.insert("future".to_owned(), serde_json::json!([1, 2]));
    object
        .get_mut("ext")
        .and_then(serde_json::Value::as_object_mut)
        .expect("ext")
        .insert("trust_domains".to_owned(), serde_json::json!({}));
    let frame = hello_frame(&serde_json::to_vec(&value).expect("json"));
    assert_eq!(decode_hello(&frame).expect("ignored"), hello());
}

#[test]
fn reject_with_absent_optional_fields_and_an_unknown_code_decodes() {
    let body = br#"{"code":"maintenance","message":"","extra":1}"#;
    let frame = raw_frame(Reject::KIND, FrameFlags::empty(), 0, 0, body);
    match decode_server_bootstrap(&frame).expect("reject") {
        ServerBootstrap::Reject(reject) => {
            assert_eq!(reject.code.reason(), None);
            assert_eq!(reject.retry_after_ms, None);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn oversize_hello_is_rejected_on_encode_and_decode() {
    let mut big = hello();
    big.client.name = "\u{1}".repeat(64);
    big.client.build = "\u{1}".repeat(64);
    big.capabilities = vec![Capability::new("\u{1}".repeat(32)); 32];
    big.validate().expect("within decoded bounds");
    let error = encode_hello(&big).expect_err("escaped json exceeds 4 KiB");
    assert!(matches!(
        error.kind(),
        ErrorKind::Oversize { limit: MAX_HELLO, actual } if actual > MAX_HELLO
    ));

    let json = serde_json::to_vec(&big).expect("json");
    assert!(matches!(
        hello_error(&hello_frame(&json)),
        ErrorKind::Oversize {
            limit: MAX_HELLO,
            ..
        }
    ));
}

#[test]
fn oversize_welcome_is_rejected_on_decode() {
    let mut value = serde_json::to_value(welcome()).expect("json");
    value["pad"] = serde_json::Value::String("a".repeat(MAX_WELCOME));
    let frame = raw_frame(
        Welcome::KIND,
        FrameFlags::empty(),
        0,
        0,
        &serde_json::to_vec(&value).expect("json"),
    );
    assert!(matches!(
        decode_server_bootstrap(&frame).map_err(|error| error.kind()),
        Err(ErrorKind::Oversize {
            limit: MAX_WELCOME,
            ..
        })
    ));
}

#[test]
fn malformed_hello_json_is_a_syntax_error() {
    assert_eq!(
        hello_error(&hello_frame(br#"{"protocol":"#)),
        ErrorKind::Json {
            fault: JsonFault::Syntax
        }
    );
    let mut json = serde_json::to_vec(&hello()).expect("json");
    json.extend_from_slice(b"{}");
    assert_eq!(
        hello_error(&hello_frame(&json)),
        ErrorKind::Json {
            fault: JsonFault::Syntax
        }
    );
}

#[test]
fn hello_missing_or_mistyped_field_is_a_data_error() {
    let mut value = hello_value();
    value.as_object_mut().expect("object").remove("idle_ms");
    let frame = hello_frame(&serde_json::to_vec(&value).expect("json"));
    assert_eq!(
        hello_error(&frame),
        ErrorKind::Json {
            fault: JsonFault::Data
        }
    );
    let mut value = hello_value();
    value["master_id"] = serde_json::Value::String("not hex".to_owned());
    let frame = hello_frame(&serde_json::to_vec(&value).expect("json"));
    assert_eq!(
        hello_error(&frame),
        ErrorKind::Json {
            fault: JsonFault::Data
        }
    );
}

#[test]
fn hello_bounds_failure_names_the_field() {
    let mut value = hello_value();
    value["codecs"] = serde_json::json!([]);
    let frame = hello_frame(&serde_json::to_vec(&value).expect("json"));
    assert_eq!(
        hello_error(&frame),
        ErrorKind::Bound {
            field: "codecs",
            reason: BoundReason::TooShort
        }
    );
}

#[test]
fn encode_hello_runs_validate_first() {
    let mut invalid = hello();
    invalid.codecs.clear();
    assert_eq!(
        encode_hello(&invalid).map_err(|error| error.kind()),
        Err(ErrorKind::Bound {
            field: "codecs",
            reason: BoundReason::TooShort
        })
    );
}

#[test]
fn a_first_frame_that_is_not_hello_is_unexpected_kind() {
    let frame = raw_frame(Ping::KIND, FrameFlags::empty(), 0, 0, br#"{"nonce":1}"#);
    assert_eq!(
        hello_error(&frame),
        ErrorKind::UnexpectedKind { kind: Ping::KIND }
    );
    let hello = encode_hello(&hello()).expect("hello");
    assert!(matches!(
        decode_server_bootstrap(hello.as_slice()).map_err(|error| error.kind()),
        Err(ErrorKind::UnexpectedKind { .. })
    ));
}

#[test]
fn hello_with_routing_fields_or_reserved_flags_is_rejected() {
    let body = serde_json::to_vec(&hello()).expect("json");
    for frame in [
        raw_frame(Hello::KIND, FrameFlags::empty(), 1, 0, &body),
        raw_frame(Hello::KIND, FrameFlags::empty(), 0, 1, &body),
        raw_frame(Hello::KIND, FrameFlags::from_bits(0x04), 0, 0, &body),
    ] {
        assert_eq!(hello_error(&frame), ErrorKind::UnexpectedHeader);
    }
}

#[test]
fn an_unreadable_hello_header_is_a_header_error() {
    assert_eq!(
        hello_error(&[1, 0]),
        ErrorKind::Header {
            fault: HeaderFault::Truncated
        }
    );
    // A v9 client's first frame does not start with `hver = 1`.
    assert_eq!(
        hello_error(br#"{"version":9,"message":{}}"#),
        ErrorKind::Header {
            fault: HeaderFault::Version(b'{')
        }
    );
}

#[test]
fn every_hello_error_becomes_a_valid_invalid_hello_reject() {
    let frames: Vec<Vec<u8>> = vec![
        vec![1, 0],
        hello_frame(b"{"),
        hello_frame(b"{}"),
        raw_frame(Ping::KIND, FrameFlags::empty(), 0, 0, b"{}"),
        hello_frame(&vec![b' '; MAX_HELLO + 1]),
    ];
    for frame in frames {
        let error = decode_hello(&frame).expect_err("invalid");
        let reject = invalid_hello_reject(&error);
        assert_eq!(reject.code.reason(), Some(RejectReason::InvalidHello));
        assert!(!reject.message.is_empty());
        let encoded = encode_reject(&reject).expect("reject encodes");
        assert_eq!(
            decode_server_bootstrap(encoded.as_slice()).expect("reject"),
            ServerBootstrap::Reject(reject)
        );
    }
}

#[test]
fn reject_message_never_echoes_peer_input() {
    let mut value = hello_value();
    value["master_id"] = serde_json::Value::String("secret-peer-text".to_owned());
    let error = decode_hello(&hello_frame(&serde_json::to_vec(&value).expect("json")))
        .expect_err("invalid");
    let reject = invalid_hello_reject(&error);
    assert!(!reject.message.contains("secret-peer-text"));
    assert_eq!(reject.master_id, None::<MasterId>);
}
