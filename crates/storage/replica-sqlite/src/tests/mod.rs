use crate::prelude::*;
#[rustfmt::skip]
use crate::migration::migrator;
use event_log::{EventHash, EventLog, EventPayload, LogEvent};
use id_base::{EventId, SessionId};
use sqlx::SqlitePool;
use time_base::Timestamp;

async fn apply_first_migration(pool: &SqlitePool) {
    let migrations = migrator();
    let mut connection = pool.acquire().await.unwrap();
    sqlx::migrate::Migrate::ensure_migrations_table(&mut *connection)
        .await
        .unwrap();
    sqlx::migrate::Migrate::apply(&mut *connection, migrations.iter().next().unwrap())
        .await
        .unwrap();
}

#[runtime_base::tokio::test]
async fn persists_and_reloads_replica_events() {
    let store = SqliteReplicaStore::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let mut log = EventLog::new(session_id);
    log.append(
        EventId::new().unwrap(),
        Timestamp::from_unix_timestamp(1).unwrap(),
        EventPayload::SessionStarted,
    )
    .unwrap();
    log.append(
        EventId::new().unwrap(),
        Timestamp::from_unix_timestamp(2).unwrap(),
        EventPayload::Message {
            content: "hello".into(),
        },
    )
    .unwrap();
    log.append(
        EventId::new().unwrap(),
        Timestamp::from_unix_timestamp(3).unwrap(),
        EventPayload::Unknown {
            event_type: "FutureEvent".into(),
            data: r#"{"value":1}"#.into(),
        },
    )
    .unwrap();
    store
        .append_events(session_id, log.events().to_vec())
        .await
        .unwrap();
    let loaded = store.load_events(session_id).await.unwrap();
    assert_eq!(loaded, log.events());
    let replica = replica::Replica::from_events(session_id, loaded).unwrap();
    assert_eq!(replica.snapshot().messages(), ["hello"]);
    assert_eq!(replica.events(), log.events());
}

#[runtime_base::tokio::test]
async fn migrations_upgrade_and_are_idempotent() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    apply_first_migration(&pool).await;

    let store = SqliteReplicaStore::from_test_pool(pool.clone())
        .await
        .unwrap();
    store.migrate().await.unwrap();

    let versions: Vec<i64> =
        sqlx::query_scalar!("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(versions, vec![1, 2, 3, 4]);
    let index_count: i64 = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM sqlite_master
             WHERE type = 'index' AND name = 'replica_events_occurred_at'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(index_count, 1);
}

#[runtime_base::tokio::test]
async fn enables_foreign_keys_and_uses_single_replica_schema() {
    let store = SqliteReplicaStore::connect("sqlite::memory:")
        .await
        .unwrap();
    let foreign_keys: i64 = sqlx::query_scalar!("PRAGMA foreign_keys")
        .fetch_one(store.pool_for_test())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(foreign_keys, 1);
    let recursive_triggers: i64 = sqlx::query_scalar!("PRAGMA recursive_triggers")
        .fetch_one(store.pool_for_test())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(recursive_triggers, 1);

    let event_schema: String = sqlx::query_scalar!(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'replica_events'"
    )
    .fetch_one(store.pool_for_test())
    .await
    .unwrap()
    .unwrap();
    assert!(!event_schema.contains("session_id"));
    assert!(event_schema.contains("length(event_id) = 16"));
    assert!(event_schema.contains("occurred_nanos BETWEEN 0 AND 999999999"));
    assert!(event_schema.contains("length(event_hash) = 32"));
    assert!(event_schema.contains("sequence >= 1"));

    let session_id = SessionId::new().unwrap();
    let mut log = EventLog::new(session_id);
    log.append(
        EventId::new().unwrap(),
        Timestamp::from_unix_timestamp(1).unwrap(),
        EventPayload::SessionStarted,
    )
    .unwrap();
    store
        .append_events(session_id, log.events().to_vec())
        .await
        .unwrap();
    let event_id = vec![0_u8; 15];
    let event_hash = vec![0_u8; 32];
    let kind = "Message".to_owned();
    let body = "{}".to_owned();
    let malformed = sqlx::query!(
        "INSERT INTO replica_events
                 (replica_ref, sequence, event_id, occurred_seconds, occurred_nanos,
                  previous_hash, event_hash, kind, body)
                 VALUES (1, ?, ?, ?, ?, ?, ?, ?, ?)",
        99_i64,
        event_id,
        10_i64,
        0_i64,
        Option::<Vec<u8>>::None,
        event_hash,
        kind,
        body,
    )
    .execute(store.pool_for_test())
    .await;
    let error = crate::rows::classified_database_error(malformed.unwrap_err(), "invalid event row");
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert!(std::error::Error::source(&error).is_some());
    assert_eq!(store.load_events(session_id).await.unwrap().len(), 1);
    let delete = sqlx::query!("DELETE FROM replica_metadata")
        .execute(store.pool_for_test())
        .await;
    delete.unwrap_err();
}

#[runtime_base::tokio::test]
async fn rejects_invalid_batches_without_persisting_them() {
    let store = SqliteReplicaStore::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let invalid = LogEvent::new(
        session_id,
        1,
        EventId::new().unwrap(),
        Timestamp::from_unix_timestamp(1).unwrap(),
        None,
        EventPayload::Message {
            content: "message before start".into(),
        },
    )
    .unwrap();
    assert!(
        store
            .append_events(session_id, vec![invalid])
            .await
            .is_err()
    );
    assert!(store.load_events(session_id).await.unwrap().is_empty());

    let mut valid_log = EventLog::new(session_id);
    valid_log
        .append(
            EventId::new().unwrap(),
            Timestamp::from_unix_timestamp(2).unwrap(),
            EventPayload::SessionStarted,
        )
        .unwrap();
    let completed = valid_log
        .append(
            EventId::new().unwrap(),
            Timestamp::from_unix_timestamp(3).unwrap(),
            EventPayload::SessionCompleted,
        )
        .unwrap();
    store
        .append_events(session_id, valid_log.events().to_vec())
        .await
        .unwrap();

    let late = LogEvent::new(
        session_id,
        3,
        EventId::new().unwrap(),
        Timestamp::from_unix_timestamp(4).unwrap(),
        Some(completed.hash()),
        EventPayload::Message {
            content: "after completion".into(),
        },
    )
    .unwrap();
    store
        .append_events(session_id, vec![late])
        .await
        .unwrap_err();

    let gap = LogEvent::new(
        session_id,
        4,
        EventId::new().unwrap(),
        Timestamp::from_unix_timestamp(5).unwrap(),
        Some(completed.hash()),
        EventPayload::Message {
            content: "sequence gap".into(),
        },
    )
    .unwrap();
    store
        .append_events(session_id, vec![gap])
        .await
        .unwrap_err();

    let corrupt = LogEvent::from_storage(
        session_id,
        3,
        EventId::new().unwrap(),
        Timestamp::from_unix_timestamp(4).unwrap(),
        Some(completed.hash()),
        EventHash::ZERO,
        EventPayload::Message {
            content: "invalid hash".into(),
        },
    );
    corrupt.unwrap_err();
    assert_eq!(store.load_events(session_id).await.unwrap().len(), 2);
    store
        .load_events(SessionId::new().unwrap())
        .await
        .unwrap_err();
}

#[test]
fn store_is_debug_send_and_sync() {
    fn assert_contract<T: std::fmt::Debug + Send + Sync>() {}

    assert_contract::<SqliteReplicaStore>();
    assert_contract::<crate::Error>();
}
