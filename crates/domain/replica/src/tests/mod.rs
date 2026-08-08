use crate::{ErrorKind, Replica};
use event_log::{EventHash, EventLog, EventPayload, LogEvent};
use id_base::Id;
use time_base::Timestamp;

#[test]
fn validates_events_and_updates_projection() {
    let session_id = Id::new_v4();
    let mut source = EventLog::new(session_id);
    let started = source
        .append(
            Id::new_v4(),
            Timestamp::from_unix_timestamp(1).unwrap(),
            EventPayload::SessionStarted,
        )
        .unwrap();
    let message = source
        .append(
            Id::new_v4(),
            Timestamp::from_unix_timestamp(2).unwrap(),
            EventPayload::Message {
                content: "hello".into(),
            },
        )
        .unwrap();
    let mut replica = Replica::new(session_id);
    assert!(replica.apply(started.clone()).unwrap());
    assert!(replica.apply(message.clone()).unwrap());
    assert!(!replica.apply(message).unwrap());
    assert_eq!(replica.snapshot().messages, vec!["hello"]);
    assert_eq!(replica.snapshot().last_sequence, 2);
}

#[test]
fn rejects_message_first_history() {
    let session_id = Id::new_v4();
    let mut event = LogEvent::from_storage(
        session_id,
        1,
        Id::new_v4(),
        Timestamp::from_unix_timestamp(1).unwrap(),
        None,
        EventHash::ZERO,
        EventPayload::Message {
            content: "message before start".into(),
        },
    );
    event = LogEvent::from_storage(
        event.session_id(),
        event.sequence(),
        event.event_id(),
        event.occurred_at(),
        event.previous_hash(),
        event.canonical_hash(),
        event.payload().clone(),
    );

    let error = Replica::from_events(session_id, vec![event]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidEvent);
}

#[test]
fn rejects_events_after_completion_and_duplicate_completion() {
    let session_id = Id::new_v4();
    let mut source = EventLog::new(session_id);
    let started = source
        .append(
            Id::new_v4(),
            Timestamp::from_unix_timestamp(1).unwrap(),
            EventPayload::SessionStarted,
        )
        .unwrap();
    let completed = source
        .append(
            Id::new_v4(),
            Timestamp::from_unix_timestamp(2).unwrap(),
            EventPayload::SessionCompleted,
        )
        .unwrap();
    let mut after_completion = LogEvent::from_storage(
        session_id,
        3,
        Id::new_v4(),
        Timestamp::from_unix_timestamp(3).unwrap(),
        Some(completed.hash()),
        EventHash::ZERO,
        EventPayload::Message {
            content: "too late".into(),
        },
    );
    after_completion = LogEvent::from_storage(
        after_completion.session_id(),
        after_completion.sequence(),
        after_completion.event_id(),
        after_completion.occurred_at(),
        after_completion.previous_hash(),
        after_completion.canonical_hash(),
        after_completion.payload().clone(),
    );
    assert!(
        Replica::from_events(
            session_id,
            vec![started.clone(), completed.clone(), after_completion]
        )
        .is_err()
    );

    let mut duplicate_completion = LogEvent::from_storage(
        session_id,
        3,
        Id::new_v4(),
        Timestamp::from_unix_timestamp(3).unwrap(),
        Some(completed.hash()),
        EventHash::ZERO,
        EventPayload::SessionCompleted,
    );
    duplicate_completion = LogEvent::from_storage(
        duplicate_completion.session_id(),
        duplicate_completion.sequence(),
        duplicate_completion.event_id(),
        duplicate_completion.occurred_at(),
        duplicate_completion.previous_hash(),
        duplicate_completion.canonical_hash(),
        duplicate_completion.payload().clone(),
    );
    assert!(
        Replica::from_events(session_id, vec![started, completed, duplicate_completion]).is_err()
    );
}

#[test]
fn round_trips_unknown_wire_events() {
    let session_id = Id::new_v4();
    let mut log = EventLog::new(session_id);
    let started = log
        .append(
            Id::new_v4(),
            Timestamp::from_unix_timestamp(1).unwrap(),
            EventPayload::SessionStarted,
        )
        .unwrap();
    let unknown = log
        .append(
            Id::new_v4(),
            Timestamp::from_unix_timestamp(2).unwrap(),
            EventPayload::Unknown {
                event_type: "FutureEvent".into(),
                data: r#"{"value":1}"#.into(),
            },
        )
        .unwrap();
    let mut replica = Replica::from_events(session_id, vec![started.clone()]).unwrap();
    assert!(replica.apply(unknown.clone()).unwrap());
    assert_eq!(replica.events(), log.events());

    let error = Replica::new(session_id)
        .apply_wire_event(&crate::to_wire_event(&unknown))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidEvent);
}
