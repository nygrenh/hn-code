use crate::SqliteSessionRepository;
use crate::migration::migrator;
use domain::ProjectId;
use id_base::Id;
use session::Session;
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

#[tokio::test]
async fn persists_and_reloads_session_with_projection() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = Id::new_v4();
    let mut session = Session::new(
        session_id,
        ProjectId::new_v4(),
        Timestamp::from_unix_timestamp(10).unwrap(),
    )
    .unwrap();
    session
        .append_message(Timestamp::from_unix_timestamp(11).unwrap(), "hello")
        .unwrap();
    session
        .create_checkpoint(Timestamp::from_unix_timestamp(12).unwrap(), "saved")
        .unwrap();
    session
        .append(session::EventInput::new(
            Timestamp::from_unix_timestamp(13).unwrap(),
            event_log::EventPayload::Unknown {
                event_type: "FutureEvent".into(),
                data: r#"{"value":1}"#.into(),
            },
        ))
        .unwrap();

    repository.create_session(session.clone()).await.unwrap();
    let loaded = repository.load_session(session_id).await.unwrap().unwrap();
    assert_eq!(loaded.snapshot(), session.snapshot());
    assert_eq!(loaded.events().last().unwrap().sequence(), 4);
}

#[tokio::test]
async fn migrations_upgrade_and_are_idempotent() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    apply_first_migration(&pool).await;

    let repository = SqliteSessionRepository::from_pool(pool.clone());
    repository.migrate().await.unwrap();
    repository.migrate().await.unwrap();

    let versions: Vec<i64> =
        sqlx::query_scalar!("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(versions, vec![1, 2, 3]);
    let index_count: i64 = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM sqlite_master
             WHERE type = 'index' AND name = 'session_events_occurred_at'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(index_count, 1);
}

#[tokio::test]
async fn retries_return_the_original_event_without_appending() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = Id::new_v4();
    repository
        .create_session(
            Session::new(
                session_id,
                ProjectId::new_v4(),
                Timestamp::from_unix_timestamp(1).unwrap(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let key = session::IdempotencyKey::new(Id::new_v4(), [7; 32]);
    let first = repository
        .append_idempotent_event(
            session_id,
            key,
            session::EventInput::new(
                Timestamp::from_unix_timestamp(2).unwrap(),
                event_log::EventPayload::Message {
                    content: "hello".into(),
                },
            ),
        )
        .await
        .unwrap();
    let retry = repository
        .append_idempotent_event(
            session_id,
            key,
            session::EventInput::new(
                Timestamp::from_unix_timestamp(99).unwrap(),
                event_log::EventPayload::Message {
                    content: "different retry input is ignored".into(),
                },
            ),
        )
        .await
        .unwrap();
    assert!(!first.replayed);
    assert!(retry.replayed);
    assert_eq!(retry.event, first.event);
    assert_eq!(retry.session.events().len(), 2);
}

#[tokio::test]
async fn mismatched_request_id_reuse_is_rejected() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = Id::new_v4();
    repository
        .create_session(
            Session::new(
                session_id,
                ProjectId::new_v4(),
                Timestamp::from_unix_timestamp(1).unwrap(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let request_id = Id::new_v4();
    repository
        .append_idempotent_event(
            session_id,
            session::IdempotencyKey::new(request_id, [1; 32]),
            session::EventInput::new(
                Timestamp::from_unix_timestamp(2).unwrap(),
                event_log::EventPayload::Message {
                    content: "hello".into(),
                },
            ),
        )
        .await
        .unwrap();
    let error = repository
        .append_idempotent_event(
            session_id,
            session::IdempotencyKey::new(request_id, [2; 32]),
            session::EventInput::new(
                Timestamp::from_unix_timestamp(3).unwrap(),
                event_log::EventPayload::Checkpoint {
                    label: "wrong".into(),
                },
            ),
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind(), crate::ErrorKind::Conflict);
    assert_eq!(
        repository
            .load_session(session_id)
            .await
            .unwrap()
            .unwrap()
            .events()
            .len(),
        2
    );
}

#[tokio::test]
async fn idempotency_survives_repository_reload() {
    let path = std::env::temp_dir().join(format!("tau-idempotency-{}.sqlite", Id::new_v4()));
    let url = format!("sqlite://{}", path.display());
    std::fs::File::create(&path).unwrap();
    let session_id = Id::new_v4();
    let key = session::IdempotencyKey::new(Id::new_v4(), [3; 32]);
    let first = {
        let repository = SqliteSessionRepository::connect(&url).await.unwrap();
        repository
            .create_session(
                Session::new(
                    session_id,
                    ProjectId::new_v4(),
                    Timestamp::from_unix_timestamp(1).unwrap(),
                )
                .unwrap(),
            )
            .await
            .unwrap();
        repository
            .append_idempotent_event(
                session_id,
                key,
                session::EventInput::new(
                    Timestamp::from_unix_timestamp(2).unwrap(),
                    event_log::EventPayload::Message {
                        content: "persisted".into(),
                    },
                ),
            )
            .await
            .unwrap()
    };
    let retry = {
        let repository = SqliteSessionRepository::connect(&url).await.unwrap();
        repository
            .append_idempotent_event(
                session_id,
                key,
                session::EventInput::new(
                    Timestamp::from_unix_timestamp(9).unwrap(),
                    event_log::EventPayload::Message {
                        content: "ignored".into(),
                    },
                ),
            )
            .await
            .unwrap()
    };
    assert!(retry.replayed);
    assert_eq!(retry.event, first.event);
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn concurrent_retries_share_one_committed_event() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = Id::new_v4();
    repository
        .create_session(
            Session::new(
                session_id,
                ProjectId::new_v4(),
                Timestamp::from_unix_timestamp(1).unwrap(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let key = session::IdempotencyKey::new(Id::new_v4(), [9; 32]);
    let first = repository.clone();
    let second = repository.clone();
    let (left, right) = tokio::join!(
        first.append_idempotent_event(
            session_id,
            key,
            session::EventInput::new(
                Timestamp::from_unix_timestamp(2).unwrap(),
                event_log::EventPayload::Message {
                    content: "left".into(),
                },
            ),
        ),
        second.append_idempotent_event(
            session_id,
            key,
            session::EventInput::new(
                Timestamp::from_unix_timestamp(3).unwrap(),
                event_log::EventPayload::Message {
                    content: "right".into(),
                },
            ),
        )
    );
    let left = left.unwrap();
    let right = right.unwrap();
    assert_ne!(left.replayed, right.replayed);
    assert_eq!(left.event, right.event);
    assert_eq!(
        repository
            .load_session(session_id)
            .await
            .unwrap()
            .unwrap()
            .events()
            .len(),
        2
    );
}

#[tokio::test]
async fn enables_foreign_keys_and_uses_single_session_schema() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let foreign_keys: i64 = sqlx::query_scalar!("PRAGMA foreign_keys")
        .fetch_one(repository.pool())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(foreign_keys, 1);

    let event_schema: String = sqlx::query_scalar!(
        "SELECT sql as \"sql!: String\" FROM sqlite_master
         WHERE type = 'table' AND name = 'session_events'"
    )
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert!(!event_schema.contains("session_id"));

    let session = Session::new(
        Id::new_v4(),
        ProjectId::new_v4(),
        Timestamp::from_unix_timestamp(10).unwrap(),
    )
    .unwrap();
    repository.create_session(session.clone()).await.unwrap();
    let delete = sqlx::query!("DELETE FROM session_metadata")
        .execute(repository.pool())
        .await;
    assert!(delete.is_err());

    let second = Session::new(
        Id::new_v4(),
        ProjectId::new_v4(),
        Timestamp::from_unix_timestamp(20).unwrap(),
    )
    .unwrap();
    assert!(repository.create_session(second).await.is_err());
}
