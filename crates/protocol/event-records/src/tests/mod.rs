use crate::prelude::*;

use id_base::{DeviceId, EventId, ItemId, MasterId, ProjectId, SessionId};
use money_base::PicoUsd;
use time_base::Timestamp;

use crate::{
    ActiveBranchSet, AllowRuleAdded, ApprovalRequested, ApprovalResolved, ArgsContent, BlobRef,
    BlockAborted, BlockCompleted, BlockStarted, BoundedText, Content, ContextRootCreated,
    ContextRootSelected, ContextSummaryFailed, ContextSummaryStarted, Criticality, MAX_EVENT_BYTES,
    Mode, ModelCallCompleted, ModelCallStarted, PlanDecided, PlanProposed, PolicySet, Recovered,
    ReplayBody, ResultContent, RoundAdmissionClosed, SessionCreated, SteerDelivered, StopApplied,
    StopRequested, SummaryChoiceAsked, SummaryChoiceResolved, TitleSet, ToolCallCompleted,
    ToolCallRequested, ToolCallStarted, TurnFinished, TurnStarted, Usage, UserMessage,
    WorkspaceActionFinished, WorkspaceActionStarted, body::REGISTRY, record::RecordWire,
};

pub(crate) use max::MaxInstance;

mod body_rules;
mod body_snapshots;
mod header;
mod max;
mod model_call;
mod snapshot;

const SESSION: SessionId = SessionId::from_bytes([7; 16]);

fn meta() -> RecordMeta {
    RecordMeta {
        event_id: EventId::from_bytes([9; 16]),
        occurred_at: Timestamp::UNIX_EPOCH,
        actor: Actor::Master,
    }
}

fn session_created() -> SessionCreated {
    SessionCreated {
        master_id: MasterId::from_bytes([1; 32]),
        project_id: ProjectId::from_bytes([2; 16]),
        mode: Mode::Agent,
        default_profile_id: None,
        ext: ExtList::empty(),
    }
}

fn genesis(body: impl Into<EventBody>) -> EncodedRecord {
    let record = EventRecord::new(ChainLink::genesis(SESSION), meta(), &body.into()).unwrap();
    EncodedRecord::encode(record).unwrap()
}

/// A header-valid record of `kind` with raw `flags` and `body` bytes.
fn raw_record(kind: u16, flags: u16, body: Vec<u8>) -> Vec<u8> {
    serde_base::encode(&RecordWire {
        format: 1,
        session_id: SESSION,
        seq: 1,
        prev_hash: None,
        event_id: EventId::from_bytes([9; 16]),
        occurred_at: 0,
        actor: Actor::Master,
        kind,
        flags,
        body,
    })
    .unwrap()
}

/// Decodes `body` bytes as a record of the known `kind`.
fn decode_body(kind: EventKind, body: Vec<u8>) -> Result<EventBody, Error> {
    let flags = kind.info().map_or(0, |info| {
        EventFlags::for_criticality(info.criticality()).bits()
    });
    let encoded = EncodedRecord::decode_strict(raw_record(kind.code(), flags, body))?;
    encoded.record().decode_body()
}

fn max_bodies() -> Vec<EventBody> {
    vec![
        SessionCreated::max_instance().into(),
        TitleSet::max_instance().into(),
        PolicySet::max_instance().into(),
        AllowRuleAdded::max_instance().into(),
        ActiveBranchSet::max_instance().into(),
        TurnStarted::max_instance().into(),
        UserMessage::max_instance().into(),
        SteerDelivered::max_instance().into(),
        TurnFinished::max_instance().into(),
        ModelCallStarted::max_instance().into(),
        ModelCallCompleted::max_instance().into(),
        RoundAdmissionClosed::max_instance().into(),
        BlockStarted::max_instance().into(),
        BlockCompleted::max_instance().into(),
        BlockAborted::max_instance().into(),
        ToolCallRequested::max_instance().into(),
        ToolCallStarted::max_instance().into(),
        ToolCallCompleted::max_instance().into(),
        ApprovalRequested::max_instance().into(),
        ApprovalResolved::max_instance().into(),
        WorkspaceActionStarted::max_instance().into(),
        WorkspaceActionFinished::max_instance().into(),
        StopRequested::max_instance().into(),
        StopApplied::max_instance().into(),
        Recovered::max_instance().into(),
        ContextSummaryStarted::max_instance().into(),
        ContextSummaryFailed::max_instance().into(),
        ContextRootCreated::max_instance().into(),
        ContextRootSelected::max_instance().into(),
        SummaryChoiceAsked::max_instance().into(),
        SummaryChoiceResolved::max_instance().into(),
        PlanProposed::max_instance().into(),
        PlanDecided::max_instance().into(),
    ]
}

#[test]
fn max_bodies_cover_every_registered_kind() {
    let kinds: Vec<EventKind> = max_bodies().iter().map(EventBody::kind).collect();
    let registered: Vec<EventKind> = REGISTRY.iter().map(|info| info.kind()).collect();
    assert_eq!(kinds, registered);
}

#[test]
fn max_size_instance_of_every_kind_fits_max_event_bytes_and_round_trips() {
    let link = ChainLink::after(
        SessionId::from_bytes([0xff; 16]),
        EventSeq::new(u64::MAX - 1).unwrap(),
        EventHash::from_bytes([0xff; 32]),
    )
    .unwrap();
    let meta = RecordMeta {
        event_id: EventId::from_bytes([0xff; 16]),
        occurred_at: Timestamp::MAX,
        actor: Actor::Device(DeviceId::from_bytes([0xff; 32])),
    };
    for body in max_bodies() {
        let record = EventRecord::new(link, meta, &body).unwrap();
        let encoded = EncodedRecord::encode(record.clone()).unwrap();
        let size = encoded.as_bytes().len();
        assert!(size <= MAX_EVENT_BYTES, "{:?} is {size} bytes", body.kind());
        let decoded = EncodedRecord::decode_strict(encoded.as_bytes().to_vec()).unwrap();
        assert_eq!(decoded, encoded);
        assert_eq!(decoded.record(), &record);
        assert_eq!(decoded.record().decode_body().unwrap(), body);
    }
}

#[test]
fn max_content_choice_is_the_larger_variant() {
    let blob = Content::Blob {
        blob: BlobRef::max_instance(),
        preview: BoundedText::max_instance(),
    };
    let args_blob = ArgsContent::Blob {
        blob: BlobRef::max_instance(),
        preview: BoundedText::max_instance(),
    };
    let len = |value: &dyn erased::Encode| value.encoded_len();
    assert!(len(&Content::max_instance()) > len(&blob));
    assert!(len(&ArgsContent::max_instance()) > len(&args_blob));
    let result_blob = ResultContent::Blob(BlobRef::max_instance());
    assert!(len(&ResultContent::max_instance()) > len(&result_blob));
    assert_eq!(
        len(&crate::ResultFields::max_instance()),
        crate::MAX_INLINE_RESULT_BYTES
    );
    let replay_blob = ReplayBody::Blob(BlobRef::max_instance());
    assert!(len(&ReplayBody::max_instance()) > len(&replay_blob));
}

mod erased {
    pub(super) trait Encode {
        fn encoded_len(&self) -> usize;
    }

    impl<T: serde::Serialize> Encode for T {
        fn encoded_len(&self) -> usize {
            serde_base::encode(self).unwrap().len()
        }
    }
}

#[test]
fn registry_codes_are_unique_and_outside_the_test_range() {
    for (index, info) in REGISTRY.iter().enumerate() {
        assert!(!info.kind().is_test_range());
        assert_ne!(info.kind().code(), 0);
        assert!(
            REGISTRY
                .iter()
                .skip(index + 1)
                .all(|other| other.kind() != info.kind())
        );
    }
}

#[test]
fn registry_marks_exactly_the_spec_critical_kinds() {
    let critical: Vec<EventKind> = REGISTRY
        .iter()
        .filter(|info| info.criticality() == Criticality::Critical)
        .map(|info| info.kind())
        .collect();
    assert_eq!(
        critical,
        [
            EventKind::SESSION_CREATED,
            EventKind::POLICY_SET,
            EventKind::ACTIVE_BRANCH_SET,
            EventKind::TURN_STARTED,
            EventKind::TURN_FINISHED,
            EventKind::CONTEXT_ROOT_CREATED,
            EventKind::CONTEXT_ROOT_SELECTED,
        ]
    );
}

#[test]
fn every_minimal_body_round_trips() {
    let body: EventBody = session_created().into();
    let encoded = genesis(session_created());
    assert_eq!(encoded.record().decode_body().unwrap(), body);
    assert_eq!(encoded.record().flags(), EventFlags::CRITICAL);
    let title = TitleSet {
        title: BoundedText::new("t").unwrap(),
        source: crate::TitleSource::User,
        item_id: Some(ItemId::from_bytes([3; 16])),
        ext: ExtList::empty(),
    };
    let encoded = genesis(title.clone());
    assert_eq!(encoded.record().flags(), EventFlags::NONE);
    assert_eq!(encoded.record().decode_body().unwrap(), title.into());
}

#[test]
fn encode_rejects_record_over_max_event_bytes() {
    let record = EventRecord::new_test_kind(
        ChainLink::genesis(SESSION),
        meta(),
        EventKind::from_code(0xF001),
        EventFlags::NONE,
        vec![0; MAX_EVENT_BYTES],
    )
    .unwrap();
    let error = EncodedRecord::encode(record).unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::TooLarge { max, .. } if max == MAX_EVENT_BYTES));
}

#[test]
fn test_kind_constructor_rejects_registered_range() {
    let error = EventRecord::new_test_kind(
        ChainLink::genesis(SESSION),
        meta(),
        EventKind::TITLE_SET,
        EventFlags::NONE,
        vec![],
    )
    .unwrap_err();
    assert!(matches!(
        error.kind(),
        ErrorKind::UnregisteredKind { kind: 0x0002 }
    ));
}

#[test]
fn writer_refuses_unknown_body() {
    let unknown = EncodedRecord::decode_strict(raw_record(0xF002, 0, vec![1, 2])).unwrap();
    let body = unknown.record().decode_body().unwrap();
    let error = EventRecord::new(ChainLink::genesis(SESSION), meta(), &body).unwrap_err();
    assert!(matches!(
        error.kind(),
        ErrorKind::UnregisteredKind { kind: 0xF002 }
    ));
}

#[test]
fn truncated_text_ends_on_a_char_boundary() {
    let text = BoundedText::<4>::truncated("aéé");
    assert_eq!(text.as_str(), "aé");
    assert_eq!(BoundedText::<10>::truncated("short").as_str(), "short");
}

#[test]
fn hash_is_the_tagged_hash_of_the_exact_bytes() {
    let encoded = genesis(session_created());
    assert_eq!(encoded.hash(), EventHash::of_record(encoded.as_bytes()));
}

#[test]
fn both_ways_to_look_through_a_project_share_a_counter() {
    use crate::ChildGroup;
    for (name, group) in [
        ("search", ChildGroup::Search),
        ("find_files", ChildGroup::Search),
        ("read_file", ChildGroup::ReadFile),
        ("Find_files", ChildGroup::Other),
    ] {
        assert_eq!(ChildGroup::from_name(name), group, "{name}");
    }
}

#[test]
fn usage_adds_up_and_a_cost_is_unknown_only_while_both_are() {
    let one = Usage {
        input: u64::MAX,
        output: 2,
        cost: Some(PicoUsd::from_pico(5)),
        ..Usage::default()
    };
    let other = Usage {
        input: 1,
        output: 3,
        ..Usage::default()
    };
    let sum = one.saturating_add(other);
    assert_eq!((sum.input, sum.output), (u64::MAX, 5));
    assert_eq!((sum.cost, sum.upstream_cost), (one.cost, None));
    assert_eq!(sum, other.saturating_add(one));
}
