//! Public API contract: auto traits and a record round trip through the root API.

use hn_code_event_records::{
    Actor, ChainLink, EncodedRecord, Error, EventBody, EventKind, EventRecord, ExtList, KindBody,
    KindClass, RecordMeta, TitleSet, TitleSource,
    re_exports::{DeviceId, EventId, SessionId, Timestamp},
};

const fn assert_send_sync<T: Send + Sync + 'static>() {}

const _: () = {
    assert_send_sync::<EncodedRecord>();
    assert_send_sync::<EventRecord>();
    assert_send_sync::<EventBody>();
    assert_send_sync::<Error>();
};

#[test]
fn title_record_round_trips_through_the_public_api() {
    let body = TitleSet {
        title: "Fix the build".try_into().unwrap(),
        source: TitleSource::User,
        item_id: None,
        ext: ExtList::empty(),
    };
    let meta = RecordMeta {
        event_id: EventId::from_bytes([1; 16]),
        occurred_at: Timestamp::from_unix_millis(1_793_968_496_789).unwrap(),
        actor: Actor::Device(DeviceId::from_bytes([2; 32])),
    };
    let link = ChainLink::genesis(SessionId::from_bytes([3; 16]));
    let record = EventRecord::new(link, meta, &body.clone().into()).unwrap();
    assert_eq!(record.kind(), TitleSet::KIND);
    assert!(matches!(record.kind_class(), KindClass::Known(info) if info.name() == "TitleSet"));

    let encoded = EncodedRecord::encode(record).unwrap();
    let decoded = EncodedRecord::decode_strict(encoded.as_bytes().to_vec()).unwrap();
    assert_eq!(decoded.hash(), encoded.hash());
    assert_eq!(decoded.record().meta(), &meta);
    assert_eq!(decoded.record().decode_body().unwrap(), body.into());
}

#[test]
fn kind_debug_shows_code_and_registered_name() {
    let kind = format!("{:?}", EventKind::TURN_STARTED);
    assert_eq!(kind, "EventKind(0x0100 TurnStarted)");
    assert_eq!(
        format!("{:?}", EventKind::from_code(0xF000)),
        "EventKind(0xf000)"
    );
}
