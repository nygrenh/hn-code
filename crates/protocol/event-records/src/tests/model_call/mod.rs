//! `ModelCallCompleted` cost, served route and replay state rules.
use crate::prelude::*;

use id_base::TurnId;
use integrity_base::BlobDigest;
use money_base::PicoUsd;

use super::{SESSION, decode_body, meta};
use crate::{
    BlobRef, BoundedText, FailureClass, MediaType, ModelCallCompleted, ModelCallStatus,
    REPLAY_MEDIA_TYPE, ReplayBody, ReplayContent, Usage,
};

fn encode<T: serde::Serialize>(value: &T) -> Vec<u8> {
    serde_base::encode(value).unwrap()
}

fn write(body: ModelCallCompleted) -> Result<EventRecord, Error> {
    EventRecord::new(ChainLink::genesis(SESSION), meta(), &body.into())
}

fn completed(replay: Option<ReplayContent>) -> ModelCallCompleted {
    ModelCallCompleted {
        turn_id: TurnId::from_bytes([1; 16]),
        round: 2,
        status: ModelCallStatus::Ok,
        finish_reason: None,
        intent_count: 0,
        error_class: None,
        usage: Usage {
            input: 10,
            output: 5,
            cost: Some(PicoUsd::from_pico(1_500)),
            ..Usage::default()
        },
        latency_ms: 7,
        first_event_ms: Some(3),
        served_model: Some(BoundedText::new("openai/gpt-5").unwrap()),
        served_provider: Some(BoundedText::new("OpenAI").unwrap()),
        replay,
        ext: ExtList::empty(),
    }
}

fn inline(format: &str, json: &str) -> ReplayContent {
    ReplayContent {
        format: BoundedText::new(format).unwrap(),
        body: ReplayBody::Inline(BoundedText::new(json).unwrap()),
    }
}

fn blob(media_type: &str) -> ReplayContent {
    ReplayContent {
        format: BoundedText::new("openrouter.reasoning_details.v1").unwrap(),
        body: ReplayBody::Blob(BlobRef {
            digest: BlobDigest::from_bytes([3; 32]),
            size: 100_000,
            media_type: MediaType::new(media_type).unwrap(),
        }),
    }
}

#[test]
fn cost_served_route_and_replay_round_trip() {
    for replay in [
        None,
        Some(inline("openrouter.reasoning_details.v1", "[]")),
        Some(blob(REPLAY_MEDIA_TYPE)),
    ] {
        let body = completed(replay);
        let record = write(body.clone()).unwrap();
        let encoded = EncodedRecord::encode(record).unwrap();
        let decoded = EncodedRecord::decode_strict(encoded.as_bytes().to_vec()).unwrap();
        assert_eq!(decoded.record().decode_body().unwrap(), body.into());
    }
}

#[test]
fn absent_cost_differs_from_zero_cost() {
    let zero = Usage {
        cost: Some(PicoUsd::ZERO),
        ..Usage::default()
    };
    assert_ne!(encode(&zero), encode(&Usage::default()));
}

#[test]
fn replay_format_must_be_a_printable_ascii_tag() {
    for bad in ["", "has space", "tâg", "tab\t"] {
        let error = write(completed(Some(inline(bad, "[]")))).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidField { field: "format" });
        let bytes = encode(&completed(Some(inline(bad, "[]"))));
        let error = decode_body(EventKind::MODEL_CALL_COMPLETED, bytes).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidField { field: "format" });
    }
}

#[test]
fn replay_format_and_inline_body_are_bounded() {
    let error = BoundedText::<64>::new("f".repeat(65)).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::TooLong {
            max: 64,
            actual: 65
        }
    );
    let error = BoundedText::<16_384>::new("j".repeat(16_385)).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::TooLong {
            max: 16_384,
            actual: 16_385
        }
    );
    let mut over = encode(&completed(Some(inline("f", &"j".repeat(16_384)))));
    // Splice one more byte into the inline text: its varint length is 0x80 0x80 0x01.
    let at = over
        .windows(3)
        .position(|window| window == [0x80, 0x80, 0x01])
        .unwrap();
    over.splice(at..at + 3, [0x81, 0x80, 0x01]);
    over.insert(at + 3, b'j');
    let error = decode_body(EventKind::MODEL_CALL_COMPLETED, over).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Decode);
}

#[test]
fn replay_blob_must_be_json() {
    let expected = ErrorKind::InvalidField {
        field: "media_type",
    };
    let body = completed(Some(blob("text/plain")));
    assert_eq!(write(body.clone()).unwrap_err().kind(), expected);
    let error = decode_body(EventKind::MODEL_CALL_COMPLETED, encode(&body)).unwrap_err();
    assert_eq!(error.kind(), expected);
}

#[test]
fn provider_billing_failure_class_is_code_16() {
    assert_eq!(FailureClass::ProviderBilling.code(), 16);
    assert_eq!(FailureClass::from_code(16), FailureClass::ProviderBilling);
}

#[test]
fn provider_model_unavailable_failure_class_is_code_17() {
    assert_eq!(FailureClass::ProviderModelUnavailable.code(), 17);
    assert_eq!(
        FailureClass::from_code(17),
        FailureClass::ProviderModelUnavailable
    );
}
