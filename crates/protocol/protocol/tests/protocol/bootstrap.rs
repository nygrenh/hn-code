//! Bootstrap JSON (S3-2 §2): additive, unknown fields ignored.
use hn_code_protocol::*;

const MASTER_HEX: &str = "0101010101010101010101010101010101010101010101010101010101010101";

fn hello_json(extra: &str) -> String {
    format!(
        r#"{{"protocol":{{"min":10,"max":10}},"codecs":["postcard","json"],"master_id":"{MASTER_HEX}","client":{{"kind":"gui","name":"g","build":"1"}},"capabilities":["deltas"],"idle_ms":45000,"ext":{{"future":1}}{extra}}}"#
    )
}

#[test]
fn hello_ignores_unknown_fields_and_reads_hex_master_id() {
    let hello: Hello = serde_json::from_str(&hello_json(r#","new_field":[1,2]"#)).expect("parse");
    hello.validate().expect("valid");
    assert_eq!(hello.master_id.to_string(), MASTER_HEX);
    assert_eq!(hello.protocol, ProtocolRange::V10);
    let codecs: Vec<_> = hello.codecs.iter().map(CodecName::codec).collect();
    assert_eq!(codecs, [Some(WireCodec::Postcard), Some(WireCodec::Json)]);
}

#[test]
fn hello_missing_a_required_field_does_not_parse() {
    let json = hello_json("").replace(r#""idle_ms":45000,"#, "");
    serde_json::from_str::<Hello>(&json).expect_err("idle_ms is required");
}

#[test]
fn hello_bounds_are_checked() {
    let mut hello: Hello = serde_json::from_str(&hello_json("")).expect("parse");
    hello.codecs.clear();
    assert_eq!(
        hello.validate().map_err(|e| e.kind()),
        Err(ErrorKind::Bound {
            field: "codecs",
            reason: BoundReason::TooShort
        })
    );
    hello.codecs = vec![CodecName::new("postcard")];
    hello.protocol = ProtocolRange { min: 11, max: 10 };
    assert_eq!(
        hello.validate().map_err(|e| e.kind()),
        Err(ErrorKind::Bound {
            field: "protocol",
            reason: BoundReason::OutOfRange
        })
    );
}

#[test]
fn idle_timeout_is_clamped_and_ping_is_a_third_of_it() {
    let mut hello: Hello = serde_json::from_str(&hello_json("")).expect("parse");
    hello.idle_ms = 1;
    assert_eq!(hello.granted_idle_ms(), MIN_IDLE_MS);
    hello.idle_ms = u32::MAX;
    assert_eq!(hello.granted_idle_ms(), MAX_IDLE_MS);
    let limits = LimitsW::paired(WireCodec::Json, DEFAULT_IDLE_MS);
    assert_eq!(limits.ping_interval_ms, 15_000);
    assert_eq!(limits.max_blob_chunk, 32_768);
    assert_eq!(limits.max_body as usize, MAX_BODY);
    let unpaired = LimitsW::unpaired(WireCodec::Postcard, DEFAULT_IDLE_MS);
    assert_eq!(unpaired.max_body as usize, UNPAIRED_MAX_BODY);
    assert_eq!(unpaired.max_blob_chunk, 49_152);
}

#[test]
fn reject_reads_absent_optional_fields_and_unknown_codes() {
    let reject: Reject =
        serde_json::from_str(r#"{"code":"busy","message":"try later","retry_after_ms":500}"#)
            .expect("parse");
    assert_eq!(reject.code.reason(), Some(RejectReason::Busy));
    assert_eq!(reject.supported, None);
    let future: Reject =
        serde_json::from_str(r#"{"code":"maintenance","message":""}"#).expect("parse");
    assert_eq!(future.code.reason(), None);
    assert_eq!(
        RejectCode::from(RejectReason::UnsupportedVersion).as_str(),
        "unsupported_version"
    );
}

#[test]
fn master_id_is_raw_bytes_in_postcard() {
    let hello: Hello = serde_json::from_str(&hello_json("")).expect("parse");
    let bytes = postcard::to_allocvec(&hello.master_id).expect("encode");
    assert_eq!(bytes, [1; 32]);
}
