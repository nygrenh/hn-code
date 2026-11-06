//! Header decode rules: canonical form, chain fields, format, flags.
use crate::prelude::*;

use super::{SESSION, genesis, raw_record, session_created};
use crate::{
    Criticality, MAX_EVENT_BYTES,
    record::{RecordWire, wire::HashBytes},
};

fn wire(seq: u64, prev_hash: Option<[u8; 32]>) -> RecordWire {
    RecordWire {
        format: 1,
        session_id: SESSION,
        seq,
        prev_hash: prev_hash.map(HashBytes),
        event_id: id_base::EventId::from_bytes([9; 16]),
        occurred_at: 0,
        actor: Actor::Master,
        kind: 0xF001,
        flags: 0,
        body: vec![],
    }
}

fn decode_kind(wire: &RecordWire) -> ErrorKind {
    EncodedRecord::decode_strict(serde_base::encode(wire).unwrap())
        .unwrap_err()
        .kind()
}

#[test]
fn decode_strict_rejects_trailing_bytes() {
    let mut bytes = genesis(session_created()).into_bytes();
    bytes.push(0);
    let error = EncodedRecord::decode_strict(bytes).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TrailingBytes);
}

#[test]
fn decode_strict_rejects_non_minimal_varint_that_decode_accepts() {
    let mut bytes = raw_record(0xF001, 0, vec![]);
    // format (1 byte) + session id (16 bytes), then seq = 1 as a one-byte varint.
    assert_eq!(bytes.get(17), Some(&1));
    bytes.splice(17..18, [0x81, 0x00]);
    let error = EncodedRecord::decode_strict(bytes.clone()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NonCanonical);
    let lenient = EncodedRecord::decode(bytes.clone()).unwrap();
    assert_eq!(lenient.record().seq(), EventSeq::FIRST);
    assert_eq!(lenient.hash(), EventHash::of_record(&bytes));
}

#[test]
fn decode_rejects_prev_hash_at_seq_one() {
    assert_eq!(
        decode_kind(&wire(1, Some([1; 32]))),
        ErrorKind::InvalidHeader { field: "prev_hash" }
    );
}

#[test]
fn decode_rejects_missing_prev_hash_after_seq_one() {
    assert_eq!(
        decode_kind(&wire(2, None)),
        ErrorKind::InvalidHeader { field: "prev_hash" }
    );
}

#[test]
fn decode_rejects_seq_zero() {
    assert_eq!(
        decode_kind(&wire(0, None)),
        ErrorKind::InvalidHeader { field: "seq" }
    );
}

#[test]
fn decode_rejects_unsupported_format() {
    let mut record = wire(1, None);
    record.format = 2;
    assert_eq!(
        decode_kind(&record),
        ErrorKind::UnsupportedFormat { format: 2 }
    );
}

#[test]
fn decode_rejects_kind_zero() {
    let mut record = wire(1, None);
    record.kind = 0;
    assert_eq!(
        decode_kind(&record),
        ErrorKind::InvalidHeader { field: "kind" }
    );
}

#[test]
fn decode_rejects_negative_occurred_at() {
    let mut record = wire(1, None);
    record.occurred_at = -1;
    assert_eq!(
        decode_kind(&record),
        ErrorKind::InvalidHeader {
            field: "occurred_at"
        }
    );
}

#[test]
fn decode_rejects_unknown_actor_variant() {
    let mut bytes = raw_record(0xF001, 0, vec![]);
    // format, session id, seq, prev_hash None, event id, occurred_at, then actor.
    let actor_at = 1 + 16 + 1 + 1 + 16 + 1;
    assert_eq!(bytes.get(actor_at), Some(&0));
    if let Some(byte) = bytes.get_mut(actor_at) {
        *byte = 2;
    }
    let error = EncodedRecord::decode_strict(bytes).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Decode);
}

#[test]
fn decode_rejects_empty_and_oversized_input() {
    assert_eq!(
        EncodedRecord::decode_strict(vec![]).unwrap_err().kind(),
        ErrorKind::Decode
    );
    let error = EncodedRecord::decode_strict(vec![0; MAX_EVENT_BYTES + 1]).unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::TooLarge { .. }));
}

#[test]
fn decode_rejects_known_kind_with_wrong_critical_flag() {
    let body = genesis(session_created()).record().body_bytes().to_vec();
    let bytes = raw_record(EventKind::SESSION_CREATED.code(), 0, body);
    let error = EncodedRecord::decode_strict(bytes).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::CriticalFlagMismatch { kind: 1 });

    let bytes = raw_record(EventKind::TITLE_SET.code(), 1, vec![0, 1, 0, 0]);
    let error = EncodedRecord::decode_strict(bytes).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::CriticalFlagMismatch { kind: 2 });
}

#[test]
fn reserved_flag_bit_makes_a_known_kind_unknown_critical() {
    let body = genesis(session_created()).record().body_bytes().to_vec();
    let bytes = raw_record(EventKind::SESSION_CREATED.code(), 0b10, body.clone());
    let encoded = EncodedRecord::decode_strict(bytes).unwrap();
    assert_eq!(
        encoded.record().kind_class(),
        KindClass::Unknown {
            criticality: Criticality::Critical
        }
    );
    let EventBody::Unknown(unknown) = encoded.record().decode_body().unwrap() else {
        panic!("reserved flag must yield an unknown body");
    };
    assert_eq!(unknown.bytes(), body.as_slice());
    assert_eq!(unknown.criticality(), Criticality::Critical);
}

#[test]
fn unknown_kind_is_preserved_and_hash_verifiable() {
    for (flags, criticality) in [(0, Criticality::NonCritical), (1, Criticality::Critical)] {
        let bytes = raw_record(0xF00F, flags, vec![0xde, 0xad]);
        let encoded = EncodedRecord::decode_strict(bytes.clone()).unwrap();
        assert_eq!(encoded.hash(), EventHash::of_record(&bytes));
        assert_eq!(encoded.as_bytes(), bytes.as_slice());
        assert_eq!(
            encoded.record().kind_class(),
            KindClass::Unknown { criticality }
        );
        let EventBody::Unknown(unknown) = encoded.record().decode_body().unwrap() else {
            panic!("test-range kind must be unknown");
        };
        assert_eq!(unknown.kind(), EventKind::from_code(0xF00F));
        assert_eq!(unknown.bytes(), [0xde, 0xad]);
    }
}

#[test]
fn record_header_fields_round_trip() {
    let encoded = genesis(session_created());
    let record = encoded.record();
    assert_eq!(record.session_id(), SESSION);
    assert_eq!(record.seq(), EventSeq::FIRST);
    assert_eq!(record.prev_hash(), None);
    assert_eq!(record.kind(), EventKind::SESSION_CREATED);
    let next = ChainLink::after(SESSION, record.seq(), encoded.hash()).unwrap();
    assert_eq!(next.seq().get(), 2);
    assert_eq!(next.prev_hash(), Some(encoded.hash()));
}

#[test]
fn chain_link_after_max_seq_overflows() {
    let error = ChainLink::after(
        SESSION,
        EventSeq::new(u64::MAX).unwrap(),
        EventHash::from_bytes([0; 32]),
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SequenceOverflow);
}
