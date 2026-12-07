//! Chain verification and projection gating through the public API.

use std::error::Error as _;

use event_records::{
    Actor, ChainLink, EventBody, EventFlags, EventKind, EventRecord, ExtList, Mode, RecordMeta,
    SessionCreated, TitleSet, TitleSource,
    re_exports::{EventId, MasterId, ProjectId, SessionId, Timestamp},
};
use hn_code_event_log::{
    Admission, ChainHead, EncodedRecord, Error, ErrorKind, EventHash, EventSeq, ProjectionGate,
    UnknownKinds, Verifier, verify_claimed, verify_genesis, verify_next,
};

const SESSION: SessionId = SessionId::from_bytes([1; 16]);
const OTHER_SESSION: SessionId = SessionId::from_bytes([2; 16]);

const fn assert_send_sync<T: Send + Sync + 'static>() {}

const _: () = {
    assert_send_sync::<Verifier>();
    assert_send_sync::<ChainHead>();
    assert_send_sync::<ProjectionGate>();
    assert_send_sync::<Error>();
};

fn meta(id: u8) -> RecordMeta {
    RecordMeta {
        event_id: EventId::from_bytes([id; 16]),
        occurred_at: Timestamp::UNIX_EPOCH,
        actor: Actor::Master,
    }
}

fn session_created() -> EventBody {
    SessionCreated {
        master_id: MasterId::from_bytes([3; 32]),
        project_id: ProjectId::from_bytes([4; 16]),
        mode: Mode::Ask,
        default_profile_id: None,
        ext: ExtList::empty(),
    }
    .into()
}

fn title(text: &str) -> EventBody {
    TitleSet {
        title: text.try_into().expect("title fits"),
        source: TitleSource::User,
        item_id: None,
        ext: ExtList::empty(),
    }
    .into()
}

fn record(link: ChainLink, body: EventBody) -> EncodedRecord {
    let record = EventRecord::new(link, meta(9), &body).expect("valid body");
    EncodedRecord::encode(record).expect("record fits")
}

fn test_kind(link: ChainLink, kind: u16, flags: EventFlags) -> EncodedRecord {
    let kind = EventKind::from_code(kind);
    let record =
        EventRecord::new_test_kind(link, meta(8), kind, flags, vec![7, 7]).expect("test kind");
    EncodedRecord::encode(record).expect("record fits")
}

fn genesis() -> EncodedRecord {
    record(ChainLink::genesis(SESSION), session_created())
}

fn after(head: &ChainHead, body: EventBody) -> EncodedRecord {
    record(head.next_link().expect("next link"), body)
}

/// Rewrites the header flags of a record whose flags byte is a single varint.
fn with_flags(record: &EncodedRecord, flags: u8) -> Vec<u8> {
    let body_len = record.record().body_bytes().len();
    let mut bytes = record.as_bytes().to_vec();
    // flags byte, then a one-byte body length, then the body.
    let flags_at = bytes.len() - body_len - 2;
    assert_eq!(
        bytes.get(flags_at),
        Some(&(record.record().flags().bits() as u8))
    );
    if let Some(byte) = bytes.get_mut(flags_at) {
        *byte = flags;
    }
    bytes
}

fn records_error_kind(error: &Error) -> event_records::ErrorKind {
    error
        .source()
        .and_then(|source| source.downcast_ref::<event_records::Error>())
        .expect("event-records error source")
        .kind()
}

#[test]
fn valid_chain_verifies_and_advances_the_head() {
    let mut verifier = Verifier::new(SESSION, UnknownKinds::Reject);
    let first = genesis();
    let head = verifier.push(&first).unwrap();
    assert_eq!(head.seq(), EventSeq::FIRST);
    let second = after(&head, title("a"));
    let head = verifier.push(&second).unwrap();
    let third = after(&head, title("b"));
    let head = verifier.push(&third).unwrap();
    assert_eq!(head.seq().get(), 3);
    assert_eq!(head.hash(), third.hash());
    assert_eq!(verifier.head(), Some(&head));

    let mut resumed = Verifier::resume(
        ChainHead::from_trusted(SESSION, second.record().seq(), second.hash()),
        UnknownKinds::Reject,
    );
    assert_eq!(resumed.push(&third).unwrap(), head);
}

#[test]
fn genesis_must_be_session_created_at_seq_one() {
    let error = verify_genesis(
        SESSION,
        &record(ChainLink::genesis(SESSION), title("x")),
        UnknownKinds::Keep,
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidGenesis);

    let head = verify_genesis(SESSION, &genesis(), UnknownKinds::Reject).unwrap();
    let not_first = after(&head, title("x"));
    let error = verify_genesis(SESSION, &not_first, UnknownKinds::Keep).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::SequenceBreak {
            expected: 1,
            actual: 2
        }
    );
}

#[test]
fn genesis_of_foreign_session_is_rejected() {
    let error = verify_genesis(OTHER_SESSION, &genesis(), UnknownKinds::Keep).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SessionMismatch { seq: 1 });
}

#[test]
fn second_session_created_is_rejected() {
    let head = verify_genesis(SESSION, &genesis(), UnknownKinds::Reject).unwrap();
    let again = after(&head, session_created());
    let error = verify_next(&head, &again, UnknownKinds::Reject).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::MisplacedGenesis { seq: 2 });
}

#[test]
fn seq_gap_is_rejected() {
    let head = verify_genesis(SESSION, &genesis(), UnknownKinds::Reject).unwrap();
    let gap_link = ChainLink::after(SESSION, EventSeq::new(2).unwrap(), head.hash()).unwrap();
    let error =
        verify_next(&head, &record(gap_link, title("x")), UnknownKinds::Reject).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::SequenceBreak {
            expected: 2,
            actual: 3
        }
    );
}

#[test]
fn seq_repeat_is_rejected() {
    let first = genesis();
    let head = verify_genesis(SESSION, &first, UnknownKinds::Reject).unwrap();
    let second = after(&head, title("x"));
    let head = verify_next(&head, &second, UnknownKinds::Reject).unwrap();
    let error = verify_next(&head, &second, UnknownKinds::Reject).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::SequenceBreak {
            expected: 3,
            actual: 2
        }
    );
}

#[test]
fn wrong_prev_hash_is_rejected() {
    let head = verify_genesis(SESSION, &genesis(), UnknownKinds::Reject).unwrap();
    let link = ChainLink::after(SESSION, head.seq(), EventHash::from_bytes([0; 32])).unwrap();
    let error = verify_next(&head, &record(link, title("x")), UnknownKinds::Reject).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PrevHashMismatch { seq: 2 });
}

#[test]
fn foreign_session_id_mid_chain_is_rejected() {
    let head = verify_genesis(SESSION, &genesis(), UnknownKinds::Reject).unwrap();
    let link = ChainLink::after(OTHER_SESSION, head.seq(), head.hash()).unwrap();
    let error = verify_next(&head, &record(link, title("x")), UnknownKinds::Reject).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SessionMismatch { seq: 2 });
}

#[test]
fn flipped_byte_breaks_the_claimed_hash_and_the_next_link() {
    let head = verify_genesis(SESSION, &genesis(), UnknownKinds::Reject).unwrap();
    let second = after(&head, title("abc"));
    let third = after(
        &ChainHead::from_trusted(SESSION, second.record().seq(), second.hash()),
        title("d"),
    );

    let mut bytes = second.as_bytes().to_vec();
    let last_title_byte = bytes.len() - 4;
    assert_eq!(bytes.get(last_title_byte), Some(&b'c'));
    if let Some(byte) = bytes.get_mut(last_title_byte) {
        *byte = b'x';
    }
    let tampered = EncodedRecord::decode_strict(bytes).unwrap();

    let error = verify_claimed(&tampered, second.record().seq(), second.hash()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::HashMismatch { seq: 2 });
    verify_claimed(&second, second.record().seq(), second.hash()).unwrap();

    let tampered_head = verify_next(&head, &tampered, UnknownKinds::Reject).unwrap();
    let error = verify_next(&tampered_head, &third, UnknownKinds::Reject).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PrevHashMismatch { seq: 3 });
}

#[test]
fn claimed_seq_mismatch_is_rejected() {
    let first = genesis();
    let error = verify_claimed(&first, EventSeq::new(2).unwrap(), first.hash()).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::SequenceBreak {
            expected: 2,
            actual: 1
        }
    );
}

#[test]
fn known_kind_with_wrong_critical_flag_is_an_invalid_record() {
    let mut verifier = Verifier::new(SESSION, UnknownKinds::Keep);
    let head = verifier.push(&genesis()).unwrap();
    let bytes = with_flags(&after(&head, title("x")), 1);
    let error = verifier.push_bytes(bytes).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRecord);
    assert_eq!(
        records_error_kind(&error),
        event_records::ErrorKind::CriticalFlagMismatch { kind: 2 }
    );
    assert_eq!(verifier.head(), Some(&head));
}

#[test]
fn reserved_flag_bit_is_treated_as_unknown_critical() {
    let first = genesis();
    let head = verify_genesis(SESSION, &first, UnknownKinds::Reject).unwrap();
    let bytes = with_flags(&after(&head, title("x")), 0b100);

    let mut master = Verifier::resume(head, UnknownKinds::Reject);
    let error = master.push_bytes(bytes.clone()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownKind { seq: 2, kind: 2 });

    let mut client = Verifier::resume(head, UnknownKinds::Keep);
    let record = client.push_bytes(bytes).unwrap();
    let mut gate = ProjectionGate::new();
    assert_eq!(gate.admit(first.record()), Admission::Project);
    assert_eq!(
        gate.admit(record.record()),
        Admission::UpgradeRequired {
            seq: EventSeq::new(2).unwrap(),
            kind: EventKind::TITLE_SET
        }
    );
}

#[test]
fn unknown_non_critical_kind_is_kept_verified_and_skipped() {
    let first = genesis();
    let head = verify_genesis(SESSION, &first, UnknownKinds::Keep).unwrap();
    let unknown = test_kind(head.next_link().unwrap(), 0xF001, EventFlags::NONE);
    let stored = EncodedRecord::decode_strict(unknown.as_bytes().to_vec()).unwrap();
    verify_claimed(&stored, unknown.record().seq(), unknown.hash()).unwrap();

    let head = verify_next(&head, &stored, UnknownKinds::Keep).unwrap();
    let next = after(&head, title("after"));
    verify_next(&head, &next, UnknownKinds::Keep).unwrap();

    let mut gate = ProjectionGate::new();
    assert_eq!(gate.admit(first.record()), Admission::Project);
    assert_eq!(gate.admit(stored.record()), Admission::Skip);
    assert_eq!(gate.admit(next.record()), Admission::Project);
    assert_eq!(gate.frozen_at(), None);
}

#[test]
fn unknown_critical_kind_freezes_projection_but_later_records_verify() {
    let mut verifier = Verifier::new(SESSION, UnknownKinds::Keep);
    let first = genesis();
    let head = verifier.push(&first).unwrap();
    let critical = test_kind(head.next_link().unwrap(), 0xF002, EventFlags::CRITICAL);
    let head = verifier.push(&critical).unwrap();
    let later = after(&head, title("later"));
    verifier.push(&later).unwrap();

    let mut gate = ProjectionGate::new();
    assert_eq!(gate.admit(first.record()), Admission::Project);
    assert_eq!(
        gate.admit(critical.record()),
        Admission::UpgradeRequired {
            seq: EventSeq::new(2).unwrap(),
            kind: EventKind::from_code(0xF002)
        }
    );
    assert_eq!(gate.admit(later.record()), Admission::Frozen);
    assert_eq!(
        gate.frozen_at(),
        Some((EventSeq::new(2).unwrap(), EventKind::from_code(0xF002)))
    );
}

#[test]
fn master_policy_rejects_unknown_kind_in_its_own_chain() {
    let mut verifier = Verifier::new(SESSION, UnknownKinds::Reject);
    let head = verifier.push(&genesis()).unwrap();
    let unknown = test_kind(head.next_link().unwrap(), 0xF003, EventFlags::NONE);
    let error = verifier.push(&unknown).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::UnknownKind {
            seq: 2,
            kind: 0xF003
        }
    );
    assert_eq!(verifier.head(), Some(&head));
}

#[test]
fn non_canonical_bytes_are_an_invalid_record() {
    let mut bytes = genesis().into_bytes();
    bytes.push(0);
    let mut verifier = Verifier::new(SESSION, UnknownKinds::Keep);
    let error = verifier.push_bytes(bytes).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRecord);
    assert_eq!(
        records_error_kind(&error),
        event_records::ErrorKind::TrailingBytes
    );
    assert_eq!(verifier.head(), None);
}

#[test]
fn next_link_at_max_seq_overflows() {
    let head = ChainHead::from_trusted(
        SESSION,
        EventSeq::new(u64::MAX).unwrap(),
        EventHash::from_bytes([0; 32]),
    );
    assert_eq!(
        head.next_link().unwrap_err().kind(),
        ErrorKind::SequenceOverflow
    );
}
