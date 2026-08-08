use crate::SqliteReplicaStore;
use crate::migration::migrator;
use event_log::{EventHash, EventLog, EventPayload, LogEvent};
use id_base::Id;
use storage_base::{SqlitePool, sqlx};
use time_base::Timestamp;

async fn apply_first_migration(pool: &SqlitePool) {
    let migrations = migrator();
    let mut connection = pool.acquire().await.unwrap();
    storage_base::sqlx::migrate::Migrate::ensure_migrations_table(&mut *connection)
        .await
        .unwrap();
    storage_base::sqlx::migrate::Migrate::apply(
        &mut *connection,
        migrations.iter().next().unwrap(),
    )
    .await
    .unwrap();
}

#[runtime_base::tokio::test]
async fn persists_and_reloads_replica_events() {
    let store = SqliteReplicaStore::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = Id::new_v4();
    let mut log = EventLog::new(session_id);
    log.append(
        Id::new_v4(),
        Timestamp::from_unix_timestamp(1).unwrap(),
        EventPayload::SessionStarted,
    )
    .unwrap();
    log.append(
        Id::new_v4(),
        Timestamp::from_unix_timestamp(2).unwrap(),
        EventPayload::Message {
            content: "hello".into(),
        },
    )
    .unwrap();
    log.append(
        Id::new_v4(),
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
    assert_eq!(replica.snapshot().messages, vec!["hello"]);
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

    let store = SqliteReplicaStore::from_pool(pool.clone());
    store.migrate().await.unwrap();
    store.migrate().await.unwrap();

    let versions: Vec<i64> =
        sqlx::query_scalar!("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(versions, vec![1, 2]);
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
        .fetch_one(store.pool())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(foreign_keys, 1);

    let event_schema: String = sqlx::query_scalar!(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'replica_events'"
    )
    .fetch_one(store.pool())
    .await
    .unwrap()
    .unwrap();
    assert!(!event_schema.contains("session_id"));

    let session_id = Id::new_v4();
    let mut log = EventLog::new(session_id);
    log.append(
        Id::new_v4(),
        Timestamp::from_unix_timestamp(1).unwrap(),
        EventPayload::SessionStarted,
    )
    .unwrap();
    store
        .append_events(session_id, log.events().to_vec())
        .await
        .unwrap();
    let delete = sqlx::query!("DELETE FROM replica_metadata")
        .execute(store.pool())
        .await;
    assert!(delete.is_err());
}

#[runtime_base::tokio::test]
async fn rejects_invalid_batches_without_persisting_them() {
    let store = SqliteReplicaStore::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = Id::new_v4();
    let invalid = LogEvent::from_storage(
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
    let invalid = LogEvent::from_storage(
        invalid.session_id(),
        invalid.sequence(),
        invalid.event_id(),
        invalid.occurred_at(),
        invalid.previous_hash(),
        invalid.canonical_hash(),
        invalid.payload().clone(),
    );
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
            Id::new_v4(),
            Timestamp::from_unix_timestamp(2).unwrap(),
            EventPayload::SessionStarted,
        )
        .unwrap();
    let completed = valid_log
        .append(
            Id::new_v4(),
            Timestamp::from_unix_timestamp(3).unwrap(),
            EventPayload::SessionCompleted,
        )
        .unwrap();
    store
        .append_events(session_id, valid_log.events().to_vec())
        .await
        .unwrap();

    let late = LogEvent::from_storage(
        session_id,
        3,
        Id::new_v4(),
        Timestamp::from_unix_timestamp(4).unwrap(),
        Some(completed.hash()),
        EventHash::ZERO,
        EventPayload::Message {
            content: "after completion".into(),
        },
    );
    let late = LogEvent::from_storage(
        late.session_id(),
        late.sequence(),
        late.event_id(),
        late.occurred_at(),
        late.previous_hash(),
        late.canonical_hash(),
        late.payload().clone(),
    );
    assert!(store.append_events(session_id, vec![late]).await.is_err());

    let gap = LogEvent::from_storage(
        session_id,
        4,
        Id::new_v4(),
        Timestamp::from_unix_timestamp(5).unwrap(),
        Some(completed.hash()),
        EventHash::ZERO,
        EventPayload::Message {
            content: "sequence gap".into(),
        },
    );
    let gap = LogEvent::from_storage(
        gap.session_id(),
        gap.sequence(),
        gap.event_id(),
        gap.occurred_at(),
        gap.previous_hash(),
        gap.canonical_hash(),
        gap.payload().clone(),
    );
    assert!(store.append_events(session_id, vec![gap]).await.is_err());

    let corrupt = LogEvent::from_storage(
        session_id,
        3,
        Id::new_v4(),
        Timestamp::from_unix_timestamp(4).unwrap(),
        Some(completed.hash()),
        EventHash::ZERO,
        EventPayload::Message {
            content: "invalid hash".into(),
        },
    );
    assert!(
        store
            .append_events(session_id, vec![corrupt])
            .await
            .is_err()
    );
    assert_eq!(store.load_events(session_id).await.unwrap().len(), 2);
    assert!(store.load_events(Id::new_v4()).await.is_err());
}
