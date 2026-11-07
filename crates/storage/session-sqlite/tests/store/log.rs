//! The event log: paging, chain verification and column/record checks on read.
use event_records::{
    ChainLink, Criticality, EncodedRecord, EventFlags, EventKind, EventRecord, EventSeq, RecordMeta,
};
use session::{ErrorKind, SessionDb, SessionEntity, re_exports::EventId};
use storage_base::SqliteDb;

use crate::support::{Fixture, assert_corrupt, at, device, kind_of};

/// Lifts the append-only triggers, so that a test can tamper with stored events.
async fn unprotected(fixture: &Fixture) -> SqliteDb {
    let raw = fixture.raw().await;
    sqlx::query!("DROP TRIGGER events_append_only_u")
        .execute(raw.pool())
        .await
        .expect("drop trigger");
    raw
}

async fn assert_log_corrupt(fixture: &Fixture) {
    assert_corrupt(fixture.db.verify_chain().await, SessionEntity::Event);
    assert_corrupt(
        fixture.db.read_events(EventSeq::FIRST, 1 << 20).await,
        SessionEntity::Event,
    );
}

#[tokio::test]
async fn verify_chain_returns_the_head_of_an_intact_log() {
    let mut fixture = Fixture::new().await;
    fixture.start_turn().await;
    let head = fixture.db.verify_chain().await.expect("verify");
    assert_eq!(Some(&head), fixture.session.head());
}

#[tokio::test]
async fn read_events_pages_whole_records_with_at_least_one() {
    let mut fixture = Fixture::new().await;
    fixture.start_turn().await;
    let head = fixture.session.head().unwrap().seq().get();
    assert!(head >= 3);

    let first = fixture
        .db
        .read_events(EventSeq::FIRST, 1)
        .await
        .expect("read");
    assert_eq!(first.records.len(), 1, "a small budget still returns one");
    assert_eq!(first.next, Some(EventSeq::new(2).unwrap()));

    let mut seen = Vec::new();
    let mut from = Some(EventSeq::FIRST);
    while let Some(start) = from {
        let page = fixture.db.read_events(start, 64).await.expect("read");
        seen.extend(page.records.iter().map(|r| r.record().seq().get()));
        from = page.next;
    }
    assert_eq!(seen, (1..=head).collect::<Vec<_>>());

    let all = fixture
        .db
        .read_events(EventSeq::FIRST, 1 << 20)
        .await
        .expect("read");
    assert_eq!(all.next, None);
    let past = EventSeq::new(head + 1).unwrap();
    let empty = fixture.db.read_events(past, 64).await.expect("read");
    assert!(empty.records.is_empty());
    assert_eq!(empty.next, None);
}

#[tokio::test]
async fn occurred_at_column_mismatch_is_corrupt() {
    let fixture = Fixture::new().await;
    let raw = unprotected(&fixture).await;
    sqlx::query!("UPDATE events SET occurred_at = occurred_at + 1 WHERE seq = 1")
        .execute(raw.pool())
        .await
        .expect("tamper");
    assert_log_corrupt(&fixture).await;
}

#[tokio::test]
async fn kind_column_mismatch_is_corrupt() {
    let fixture = Fixture::new().await;
    let raw = unprotected(&fixture).await;
    sqlx::query!("UPDATE events SET kind = kind + 1 WHERE seq = 1")
        .execute(raw.pool())
        .await
        .expect("tamper");
    assert_log_corrupt(&fixture).await;
}

#[tokio::test]
async fn actor_column_mismatch_is_corrupt() {
    let fixture = Fixture::new().await;
    let raw = unprotected(&fixture).await;
    sqlx::query!("UPDATE events SET actor_kind = 'master', actor_device = NULL WHERE seq = 1")
        .execute(raw.pool())
        .await
        .expect("tamper");
    assert_log_corrupt(&fixture).await;
}

#[tokio::test]
async fn turn_column_mismatch_is_corrupt() {
    let fixture = Fixture::new().await;
    let raw = unprotected(&fixture).await;
    sqlx::query!("UPDATE events SET turn_id = zeroblob(16) WHERE seq = 1")
        .execute(raw.pool())
        .await
        .expect("tamper");
    assert_log_corrupt(&fixture).await;
}

#[tokio::test]
async fn hash_column_mismatch_is_corrupt() {
    let fixture = Fixture::new().await;
    let raw = unprotected(&fixture).await;
    sqlx::query!("UPDATE events SET hash = zeroblob(32) WHERE seq = 1")
        .execute(raw.pool())
        .await
        .expect("tamper");
    assert_log_corrupt(&fixture).await;
}

#[tokio::test]
async fn a_changed_record_byte_is_corrupt() {
    let fixture = Fixture::new().await;
    let raw = unprotected(&fixture).await;
    sqlx::query!(
        "UPDATE events SET record = CAST(substr(record, 1, length(record) - 1) || x'FF' AS BLOB) WHERE seq = 1"
    )
    .execute(raw.pool())
    .await
    .expect("tamper");
    assert_log_corrupt(&fixture).await;
}

#[tokio::test]
async fn an_unknown_kind_is_stored_but_fails_verification_on_the_master() {
    let fixture = Fixture::new().await;
    let head = *fixture.session.head().unwrap();
    let kind = EventKind::from_code(0xF001);
    let record = EventRecord::new_test_kind(
        ChainLink::after(head.session_id(), head.seq(), head.hash()).unwrap(),
        RecordMeta {
            event_id: EventId::from_bytes([200; 16]),
            occurred_at: at(9),
            actor: event_records::Actor::Master,
        },
        kind,
        EventFlags::for_criticality(Criticality::NonCritical),
        Vec::new(),
    )
    .unwrap();
    let encoded = EncodedRecord::encode(record).unwrap();
    let raw = fixture.raw().await;
    let event_id = [200_u8; 16].to_vec();
    let bytes = encoded.as_bytes();
    let hash = encoded.hash().as_bytes().to_vec();
    sqlx::query!(
        "INSERT INTO events (seq, event_id, kind, flags, occurred_at, actor_kind, record, hash)
         VALUES (2, ?1, 61441, 0, 9, 'master', ?2, ?3)",
        event_id,
        bytes,
        hash,
    )
    .execute(raw.pool())
    .await
    .expect("insert");
    assert_eq!(
        fixture
            .db
            .read_events(EventSeq::new(2).unwrap(), 1024)
            .await
            .expect("an unknown kind stays readable")
            .records,
        [encoded]
    );
    assert_corrupt(fixture.db.verify_chain().await, SessionEntity::Event);
}

#[tokio::test]
async fn meta_is_returned_as_created_and_a_tampered_row_is_corrupt() {
    let fixture = Fixture::new().await;
    let meta = fixture.db.meta().await.expect("meta");
    assert_eq!(meta.created_by, device());
    let raw = fixture.raw().await;
    sqlx::query!("DELETE FROM session_meta")
        .execute(raw.pool())
        .await
        .expect("tamper");
    assert!(matches!(
        kind_of(fixture.db.meta().await),
        ErrorKind::Corrupt {
            entity: SessionEntity::Session,
            ..
        }
    ));
}
