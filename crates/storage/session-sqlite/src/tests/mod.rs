use crate::prelude::*;
#[rustfmt::skip]
use crate::migration::migrator;
use domain::ProjectId;
use id_base::{CommandIdentity, RequestId, SessionId};
use session::Session;
use sqlx::SqlitePool;
use std::sync::atomic::{AtomicU64, Ordering};
use time_base::Timestamp;

static NEXT_TEST_DATABASE: AtomicU64 = AtomicU64::new(0);

struct TempDatabase {
    path: std::path::PathBuf,
}

impl TempDatabase {
    fn new() -> Self {
        loop {
            let directory = std::env::temp_dir().join(format!(
                "tau-session-test-{}-{}",
                std::process::id(),
                NEXT_TEST_DATABASE.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::create_dir(&directory) {
                Ok(()) => {
                    let path = directory.join("session.sqlite");
                    std::fs::File::create(&path).expect("session test database file");
                    return Self { path };
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("failed to create session test directory: {error}"),
            }
        }
    }

    fn url(&self) -> String {
        format!("sqlite://{}", self.path.display())
    }
}

impl Drop for TempDatabase {
    fn drop(&mut self) {
        let directory = self.path.parent().expect("session test database directory");
        if let Err(error) = std::fs::remove_dir_all(directory) {
            eprintln!(
                "failed to clean up session test directory {}: {error}",
                directory.display()
            );
        }
    }
}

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

/// Applies migrations in the half-open index range `[start, end)` (0-based).
/// Callers making multiple calls on the same pool must pass disjoint ranges:
/// `Migrate::apply` does not check `_sqlx_migrations` and would otherwise
/// reapply an already-applied migration and fail on its `CREATE TABLE`.
async fn apply_migrations_range(pool: &SqlitePool, start: usize, end: usize) {
    let migrations = migrator();
    let mut connection = pool.acquire().await.unwrap();
    sqlx::migrate::Migrate::ensure_migrations_table(&mut *connection)
        .await
        .unwrap();
    for migration in migrations.iter().skip(start).take(end - start) {
        sqlx::migrate::Migrate::apply(&mut *connection, migration)
            .await
            .unwrap();
    }
}

fn hex_blob(bytes: &[u8]) -> String {
    let mut encoded = String::with_capacity(bytes.len() * 2 + 3);
    encoded.push_str("x'");
    for byte in bytes {
        encoded.push_str(&format!("{byte:02x}"));
    }
    encoded.push('\'');
    encoded
}

/// The 0007 migration reshapes every table, so a fixture built on the
/// pre-migration (singleton) schema cannot be expressed with compile-time
/// checked `sqlx::query!` macros, which are validated against the final
/// schema. These fixture inserts intentionally use `sqlx::raw_sql` with
/// inline literals instead (`raw_sql` is not a prepared-statement API and so
/// is exempt from the workspace's compile-time-checked-query convention);
/// the post-migration assertions below use the checked macros as usual.
#[tokio::test]
async fn multi_session_migration_reshapes_legacy_data() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    apply_migrations_range(&pool, 0, 6).await;

    let session_id = SessionId::new().unwrap().as_bytes().to_vec();
    let project_id = ProjectId::new().unwrap().as_bytes().to_vec();
    let event_id = vec![1_u8; 16];
    let event_hash = vec![2_u8; 32];
    let request_id = vec![3_u8; 16];
    let command_identity = vec![4_u8; 32];
    let creation_request_id = vec![5_u8; 16];
    let creation_identity = vec![6_u8; 32];

    let fixture = format!(
        "INSERT INTO session_metadata
             (singleton, session_id, project_id, created_seconds, created_nanos, status)
             VALUES (1, {}, {}, 10, 0, 'active');
         INSERT INTO session_events
             (session_ref, sequence, event_id, occurred_seconds, occurred_nanos,
              previous_hash, event_hash, kind, body)
             VALUES (1, 1, {}, 10, 0, NULL, {}, 'SessionStarted', 'null');
         INSERT INTO session_idempotency
             (session_id, request_id, command_identity, outcome, event_sequence)
             VALUES ({}, {}, {}, 'event', 1);
         INSERT INTO session_creation_idempotency
             (singleton, request_id, command_identity, session_id)
             VALUES (1, {}, {}, {});",
        hex_blob(&session_id),
        hex_blob(&project_id),
        hex_blob(&event_id),
        hex_blob(&event_hash),
        hex_blob(&session_id),
        hex_blob(&request_id),
        hex_blob(&command_identity),
        hex_blob(&creation_request_id),
        hex_blob(&creation_identity),
        hex_blob(&session_id),
    );
    sqlx::raw_sql(&fixture).execute(&pool).await.unwrap();

    apply_migrations_range(&pool, 6, 7).await;

    let metadata = sqlx::query!(
        "SELECT session_id, project_id, created_seconds, created_nanos, status
         FROM session_metadata WHERE session_id = ?",
        session_id,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(metadata.project_id, project_id);
    assert_eq!(metadata.status, "active");

    let event = sqlx::query!(
        "SELECT session_ref, sequence, event_id FROM session_events WHERE session_ref = ?",
        session_id,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(event.session_ref, session_id);
    assert_eq!(event.sequence, 1);
    assert_eq!(event.event_id, event_id);

    let idempotency = sqlx::query!(
        "SELECT request_id, event_sequence FROM session_idempotency WHERE session_id = ?",
        session_id,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(idempotency.request_id, request_id);
    assert_eq!(idempotency.event_sequence, 1);

    let creation = sqlx::query!(
        "SELECT session_id FROM session_creation_idempotency WHERE request_id = ?",
        creation_request_id,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(creation.session_id, session_id);
}

#[tokio::test]
async fn persists_and_reloads_session_with_projection() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let mut session = Session::new(
        session_id,
        ProjectId::new().unwrap(),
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
        .append(
            session::EventInput::new(
                Timestamp::from_unix_timestamp(13).unwrap(),
                event_log::EventPayload::Unknown {
                    event_type: "FutureEvent".into(),
                    data: r#"{"value":1}"#.into(),
                },
            )
            .unwrap(),
        )
        .unwrap();

    repository.create_session(session.clone()).await.unwrap();
    let loaded = repository.load_session(session_id).await.unwrap().unwrap();
    assert_eq!(loaded.snapshot(), session.snapshot());
    assert_eq!(loaded.events().last().unwrap().sequence(), 4);
}

fn creation_fixture() -> (Session, session::IdempotencyKey) {
    let session = Session::new(
        SessionId::new().unwrap(),
        ProjectId::new().unwrap(),
        Timestamp::from_unix_timestamp(10).unwrap(),
    )
    .unwrap();
    let key = session::IdempotencyKey::new(
        RequestId::new().unwrap(),
        CommandIdentity::from_bytes([7; 32]),
    );
    (session, key)
}

#[tokio::test]
async fn idempotent_creation_replays_the_exact_session() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let (session, key) = creation_fixture();
    let first = repository
        .create_session_idempotent(session.clone(), key)
        .await
        .unwrap();
    let different_candidate = Session::new(
        SessionId::new().unwrap(),
        ProjectId::new().unwrap(),
        Timestamp::from_unix_timestamp(99).unwrap(),
    )
    .unwrap();
    let retry = repository
        .create_session_idempotent(different_candidate, key)
        .await
        .unwrap();
    assert!(!first.replayed());
    assert!(retry.replayed());
    assert_eq!(retry.session(), &session);
    assert_eq!(
        repository.load_created_session(key).await.unwrap(),
        Some(retry)
    );
}

#[tokio::test]
async fn creation_request_reuse_with_another_identity_is_a_conflict() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let (session, key) = creation_fixture();
    repository
        .create_session_idempotent(session, key)
        .await
        .unwrap();
    let conflicting_key =
        session::IdempotencyKey::new(key.request_id(), CommandIdentity::from_bytes([8; 32]));
    let error = repository
        .load_created_session(conflicting_key)
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
}

#[tokio::test]
async fn concurrent_creation_retries_converge_on_one_session() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let (first_candidate, key) = creation_fixture();
    let second_candidate = Session::new(
        SessionId::new().unwrap(),
        ProjectId::new().unwrap(),
        Timestamp::from_unix_timestamp(20).unwrap(),
    )
    .unwrap();
    let (first, second) = tokio::join!(
        repository.create_session_idempotent(first_candidate, key),
        repository.create_session_idempotent(second_candidate, key),
    );
    let first = first.unwrap();
    let second = second.unwrap();
    assert_ne!(first.replayed(), second.replayed());
    assert_eq!(first.session(), second.session());
}

#[tokio::test]
async fn independent_repositories_concurrently_replay_one_creation() {
    let database = TempDatabase::new();
    let first_repository = SqliteSessionRepository::connect(&database.url())
        .await
        .unwrap();
    let second_repository = SqliteSessionRepository::connect(&database.url())
        .await
        .unwrap();
    let (first_candidate, key) = creation_fixture();
    let second_candidate = Session::new(
        SessionId::new().unwrap(),
        ProjectId::new().unwrap(),
        Timestamp::from_unix_timestamp(20).unwrap(),
    )
    .unwrap();

    let (first, second) = tokio::join!(
        first_repository.create_session_idempotent(first_candidate, key),
        second_repository.create_session_idempotent(second_candidate, key),
    );
    let first = first.unwrap();
    let second = second.unwrap();

    assert_ne!(first.replayed(), second.replayed());
    assert_eq!(first.session(), second.session());
    assert_eq!(
        first_repository.load_created_session(key).await.unwrap(),
        Some(if first.replayed() { first } else { second })
    );
}

#[tokio::test]
async fn creation_replay_survives_repository_restart() {
    let database = TempDatabase::new();
    let (session, key) = creation_fixture();
    {
        let repository = SqliteSessionRepository::connect(&database.url())
            .await
            .unwrap();
        repository
            .create_session_idempotent(session.clone(), key)
            .await
            .unwrap();
    }
    let reopened = SqliteSessionRepository::connect(&database.url())
        .await
        .unwrap();
    let replay = reopened.load_created_session(key).await.unwrap().unwrap();
    assert!(replay.replayed());
    assert_eq!(replay.session(), &session);
}

#[tokio::test]
async fn unpolled_creation_future_leaves_no_durable_result() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let (session, key) = creation_fixture();
    let future = repository.create_session_idempotent(session, key);
    drop(future);
    assert_eq!(repository.load_created_session(key).await.unwrap(), None);
}

#[tokio::test]
async fn creation_request_cannot_be_reused_for_an_append() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let (session, creation_key) = creation_fixture();
    let session_id = session.id();
    repository
        .create_session_idempotent(session, creation_key)
        .await
        .unwrap();
    let append_key = session::IdempotencyKey::new(
        creation_key.request_id(),
        CommandIdentity::from_bytes([9; 32]),
    );
    let error = repository
        .append_idempotent_event(
            session_id,
            append_key,
            session::EventInput::new(
                Timestamp::from_unix_timestamp(11).unwrap(),
                event_log::EventPayload::Message {
                    content: "must conflict".into(),
                },
            )
            .unwrap(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
    assert_eq!(
        repository
            .load_session(session_id)
            .await
            .unwrap()
            .unwrap()
            .events()
            .len(),
        1
    );
}

#[tokio::test]
async fn event_pages_are_bounded_ordered_and_cursor_aware() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let mut session = Session::new(
        session_id,
        ProjectId::new().unwrap(),
        Timestamp::from_unix_timestamp(1).unwrap(),
    )
    .unwrap();
    for sequence in 2..=5 {
        session
            .append_message(
                Timestamp::from_unix_timestamp(sequence).unwrap(),
                format!("event {sequence}"),
            )
            .unwrap();
    }
    repository.create_session(session.clone()).await.unwrap();

    let first = repository
        .load_event_page(session_id, 2, 2)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        first
            .events()
            .iter()
            .map(event_log::LogEvent::sequence)
            .collect::<Vec<_>>(),
        [2, 3]
    );
    assert!(first.has_more());
    assert_eq!(first.persisted_last_sequence(), 5);
    assert_eq!(
        first.cursor_hash(),
        Some(session.events().first().expect("first event").hash())
    );

    let second = repository
        .load_event_page(session_id, 4, 2)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        second
            .events()
            .iter()
            .map(event_log::LogEvent::sequence)
            .collect::<Vec<_>>(),
        [4, 5]
    );
    assert!(!second.has_more());
    assert_eq!(
        second.cursor_hash(),
        Some(session.events().get(2).expect("third event").hash())
    );

    let end = repository
        .load_event_page(session_id, 6, 2)
        .await
        .unwrap()
        .unwrap();
    assert!(end.events().is_empty());
    assert!(!end.has_more());
    assert_eq!(
        end.cursor_hash(),
        Some(session.events().get(4).expect("fifth event").hash())
    );

    let ahead = repository
        .load_event_page(session_id, 7, 2)
        .await
        .unwrap_err();
    assert_eq!(ahead.kind(), ErrorKind::Conflict);

    let zero_limit = repository
        .load_event_page(session_id, 1, 0)
        .await
        .unwrap_err();
    assert_eq!(zero_limit.kind(), ErrorKind::Conflict);

    let oversized_limit = repository
        .load_event_page(session_id, 1, session::MAX_SESSION_EVENT_PAGE_EVENTS + 1)
        .await
        .unwrap_err();
    assert_eq!(oversized_limit.kind(), ErrorKind::Conflict);
}

#[tokio::test]
async fn event_page_rejects_metadata_without_initial_event() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let session_id_bytes = session_id.as_bytes().to_vec();
    let project_id = ProjectId::new().unwrap().as_bytes().to_vec();
    let created_seconds = 1_i64;
    let created_nanos = 0_i64;
    let status = "active".to_owned();
    sqlx::query!(
        "INSERT INTO session_metadata
             (session_id, project_id, created_seconds, created_nanos, status)
             VALUES (?, ?, ?, ?, ?)",
        session_id_bytes,
        project_id,
        created_seconds,
        created_nanos,
        status,
    )
    .execute(repository.pool_for_test())
    .await
    .unwrap();

    let error = repository
        .load_event_page(session_id, 1, 2)
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
}

#[tokio::test]
async fn migrations_upgrade_and_are_idempotent() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    apply_first_migration(&pool).await;

    let repository = SqliteSessionRepository::from_test_pool(pool.clone())
        .await
        .unwrap();
    repository.migrate().await.unwrap();

    let versions: Vec<i64> = sqlx::query_scalar!(
        "SELECT version AS \"version!: i64\" FROM _sqlx_migrations ORDER BY version"
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(versions, vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]);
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
    let session_id = SessionId::new().unwrap();
    repository
        .create_session(
            Session::new(
                session_id,
                ProjectId::new().unwrap(),
                Timestamp::from_unix_timestamp(1).unwrap(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let key = session::IdempotencyKey::new(
        RequestId::new().unwrap(),
        CommandIdentity::from_bytes([7; 32]),
    );
    let first = repository
        .append_idempotent_event(
            session_id,
            key,
            session::EventInput::new(
                Timestamp::from_unix_timestamp(2).unwrap(),
                event_log::EventPayload::Message {
                    content: "hello".into(),
                },
            )
            .unwrap(),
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
            )
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(!first.replayed());
    assert!(retry.replayed());
    assert_eq!(retry.event(), first.event());
    assert_eq!(retry.session().events().len(), 2);
}

#[tokio::test]
async fn mismatched_request_id_reuse_is_rejected() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    repository
        .create_session(
            Session::new(
                session_id,
                ProjectId::new().unwrap(),
                Timestamp::from_unix_timestamp(1).unwrap(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let request_id = RequestId::new().unwrap();
    repository
        .append_idempotent_event(
            session_id,
            session::IdempotencyKey::new(request_id, CommandIdentity::from_bytes([1; 32])),
            session::EventInput::new(
                Timestamp::from_unix_timestamp(2).unwrap(),
                event_log::EventPayload::Message {
                    content: "hello".into(),
                },
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let error = repository
        .append_idempotent_event(
            session_id,
            session::IdempotencyKey::new(request_id, CommandIdentity::from_bytes([2; 32])),
            session::EventInput::new(
                Timestamp::from_unix_timestamp(3).unwrap(),
                event_log::EventPayload::Checkpoint {
                    label: "wrong".into(),
                },
            )
            .unwrap(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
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
    let database = TempDatabase::new();
    let url = database.url();
    let session_id = SessionId::new().unwrap();
    let key = session::IdempotencyKey::new(
        RequestId::new().unwrap(),
        CommandIdentity::from_bytes([3; 32]),
    );
    let first = {
        let repository = SqliteSessionRepository::connect(&url).await.unwrap();
        repository
            .create_session(
                Session::new(
                    session_id,
                    ProjectId::new().unwrap(),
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
                )
                .unwrap(),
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
                )
                .unwrap(),
            )
            .await
            .unwrap()
    };
    assert!(retry.replayed());
    assert_eq!(retry.event(), first.event());
}

#[tokio::test]
async fn schema_contains_length_and_range_guards() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let event_schema: String = sqlx::query_scalar!(
        "SELECT sql as \"sql!: String\" FROM sqlite_master
         WHERE type = 'table' AND name = 'session_events'"
    )
    .fetch_one(repository.pool_for_test())
    .await
    .unwrap();
    assert!(event_schema.contains("length(event_id) = 16"));
    assert!(event_schema.contains("occurred_nanos BETWEEN 0 AND 999999999"));
    assert!(event_schema.contains("length(event_hash) = 32"));
    assert!(event_schema.contains("sequence >= 1"));

    let creation_schema: String = sqlx::query_scalar!(
        "SELECT sql as \"sql!: String\" FROM sqlite_master
         WHERE type = 'table' AND name = 'session_creation_idempotency'"
    )
    .fetch_one(repository.pool_for_test())
    .await
    .unwrap();
    assert!(creation_schema.contains("length(request_id) = 16"));
    assert!(creation_schema.contains("length(command_identity) = 32"));
    assert!(creation_schema.contains("length(session_id) = 16"));

    let session = Session::new(
        SessionId::new().unwrap(),
        ProjectId::new().unwrap(),
        Timestamp::from_unix_timestamp(10).unwrap(),
    )
    .unwrap();
    let session_id = session.id();
    repository.create_session(session).await.unwrap();
    let valid_session_id = session_id.as_bytes().to_vec();
    for (request_id, command_identity, stored_session_id) in [
        (vec![0_u8; 15], vec![0_u8; 32], valid_session_id.clone()),
        (vec![0_u8; 16], vec![0_u8; 31], valid_session_id.clone()),
        (vec![0_u8; 16], vec![0_u8; 32], vec![0_u8; 15]),
    ] {
        let malformed_creation = sqlx::query!(
            "INSERT INTO session_creation_idempotency
             (request_id, command_identity, session_id)
             VALUES (?, ?, ?)",
            request_id,
            command_identity,
            stored_session_id,
        )
        .execute(repository.pool_for_test())
        .await;
        malformed_creation.unwrap_err();
    }

    let event_id = vec![0_u8; 15];
    let event_hash = vec![0_u8; 32];
    let kind = "Message".to_owned();
    let body = "{}".to_owned();
    let malformed = sqlx::query!(
        "INSERT INTO session_events
         (session_ref, sequence, event_id, occurred_seconds, occurred_nanos,
          previous_hash, event_hash, kind, body)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        valid_session_id,
        99_i64,
        event_id,
        10_i64,
        0_i64,
        Option::<Vec<u8>>::None,
        event_hash,
        kind,
        body,
    )
    .execute(repository.pool_for_test())
    .await;
    let error =
        crate::repository::classified_database_error(malformed.unwrap_err(), "invalid event row");
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert!(std::error::Error::source(&error).is_some());
    assert_eq!(
        repository
            .load_session(session_id)
            .await
            .unwrap()
            .unwrap()
            .events()
            .len(),
        1
    );
}

#[test]
fn repository_is_debug_send_and_sync() {
    fn assert_contract<T: std::fmt::Debug + Send + Sync>() {}

    assert_contract::<SqliteSessionRepository>();
    assert_contract::<crate::Error>();
}

#[tokio::test]
async fn concurrent_retries_share_one_committed_event() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    repository
        .create_session(
            Session::new(
                session_id,
                ProjectId::new().unwrap(),
                Timestamp::from_unix_timestamp(1).unwrap(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let key = session::IdempotencyKey::new(
        RequestId::new().unwrap(),
        CommandIdentity::from_bytes([9; 32]),
    );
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
            )
            .unwrap(),
        ),
        second.append_idempotent_event(
            session_id,
            key,
            session::EventInput::new(
                Timestamp::from_unix_timestamp(3).unwrap(),
                event_log::EventPayload::Message {
                    content: "right".into(),
                },
            )
            .unwrap(),
        )
    );
    let left = left.unwrap();
    let right = right.unwrap();
    assert_ne!(left.replayed(), right.replayed());
    assert_eq!(left.event(), right.event());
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
async fn independent_repositories_concurrently_replay_one_append() {
    let database = TempDatabase::new();
    let first_repository = SqliteSessionRepository::connect(&database.url())
        .await
        .unwrap();
    let second_repository = SqliteSessionRepository::connect(&database.url())
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    first_repository
        .create_session(
            Session::new(
                session_id,
                ProjectId::new().unwrap(),
                Timestamp::from_unix_timestamp(1).unwrap(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let key = session::IdempotencyKey::new(
        RequestId::new().unwrap(),
        CommandIdentity::from_bytes([10; 32]),
    );

    let (first, second) = tokio::join!(
        first_repository.append_idempotent_event(
            session_id,
            key,
            session::EventInput::new(
                Timestamp::from_unix_timestamp(2).unwrap(),
                event_log::EventPayload::Message {
                    content: "first candidate".into(),
                },
            )
            .unwrap(),
        ),
        second_repository.append_idempotent_event(
            session_id,
            key,
            session::EventInput::new(
                Timestamp::from_unix_timestamp(3).unwrap(),
                event_log::EventPayload::Message {
                    content: "second candidate".into(),
                },
            )
            .unwrap(),
        ),
    );
    let first = first.unwrap();
    let second = second.unwrap();

    assert_ne!(first.replayed(), second.replayed());
    assert_eq!(first.event(), second.event());
    assert_eq!(
        first_repository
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
async fn enables_foreign_keys_and_blocks_deleting_a_referenced_session() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let foreign_keys: i64 = sqlx::query_scalar!("PRAGMA foreign_keys")
        .fetch_one(repository.pool_for_test())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(foreign_keys, 1);
    let recursive_triggers: i64 = sqlx::query_scalar!("PRAGMA recursive_triggers")
        .fetch_one(repository.pool_for_test())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(recursive_triggers, 1);

    let session = Session::new(
        SessionId::new().unwrap(),
        ProjectId::new().unwrap(),
        Timestamp::from_unix_timestamp(10).unwrap(),
    )
    .unwrap();
    repository.create_session(session.clone()).await.unwrap();
    let delete = sqlx::query!("DELETE FROM session_metadata")
        .execute(repository.pool_for_test())
        .await;
    delete.unwrap_err();
}

#[tokio::test]
async fn recreating_the_same_session_id_conflicts() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session = Session::new(
        SessionId::new().unwrap(),
        ProjectId::new().unwrap(),
        Timestamp::from_unix_timestamp(10).unwrap(),
    )
    .unwrap();
    repository.create_session(session.clone()).await.unwrap();
    let error = repository.create_session(session).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
    assert!(std::error::Error::source(&error).is_some());
}

#[tokio::test]
async fn two_distinct_sessions_coexist_without_conflict() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let first = Session::new(
        SessionId::new().unwrap(),
        ProjectId::new().unwrap(),
        Timestamp::from_unix_timestamp(10).unwrap(),
    )
    .unwrap();
    let second = Session::new(
        SessionId::new().unwrap(),
        ProjectId::new().unwrap(),
        Timestamp::from_unix_timestamp(20).unwrap(),
    )
    .unwrap();
    repository.create_session(first.clone()).await.unwrap();
    repository.create_session(second.clone()).await.unwrap();
    assert_eq!(
        repository
            .load_session(first.id())
            .await
            .unwrap()
            .unwrap()
            .snapshot(),
        first.snapshot()
    );
    assert_eq!(
        repository
            .load_session(second.id())
            .await
            .unwrap()
            .unwrap()
            .snapshot(),
        second.snapshot()
    );
}

/// Regression test for the pre-multi-session bug where `load_session_from`
/// and `load_event_page` had no `session_ref` filter: two sessions whose
/// sequences collide (both start at 1) must never leak each other's events.
#[tokio::test]
async fn sessions_with_colliding_sequences_are_isolated() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let mut first = Session::new(
        SessionId::new().unwrap(),
        ProjectId::new().unwrap(),
        Timestamp::from_unix_timestamp(1).unwrap(),
    )
    .unwrap();
    first
        .append_message(Timestamp::from_unix_timestamp(2).unwrap(), "first session")
        .unwrap();
    let mut second = Session::new(
        SessionId::new().unwrap(),
        ProjectId::new().unwrap(),
        Timestamp::from_unix_timestamp(1).unwrap(),
    )
    .unwrap();
    second
        .append_message(Timestamp::from_unix_timestamp(2).unwrap(), "second session")
        .unwrap();
    repository.create_session(first.clone()).await.unwrap();
    repository.create_session(second.clone()).await.unwrap();

    let loaded_first = repository.load_session(first.id()).await.unwrap().unwrap();
    assert_eq!(loaded_first.events(), first.events());
    let loaded_second = repository.load_session(second.id()).await.unwrap().unwrap();
    assert_eq!(loaded_second.events(), second.events());

    let first_page = repository
        .load_event_page(first.id(), 1, 10)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first_page.events(), first.events());
    let second_page = repository
        .load_event_page(second.id(), 1, 10)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second_page.events(), second.events());
}

#[tokio::test]
async fn list_sessions_are_bounded_ordered_and_cursor_aware() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let mut ids = Vec::new();
    for seconds in [10, 20, 30] {
        let session = Session::new(
            SessionId::new().unwrap(),
            ProjectId::new().unwrap(),
            Timestamp::from_unix_timestamp(seconds).unwrap(),
        )
        .unwrap();
        ids.push(session.id());
        repository.create_session(session).await.unwrap();
    }
    let [first_id, second_id, third_id] = ids[..] else {
        panic!("expected exactly three session ids");
    };

    let first_page = repository.list_session_summaries(None, 2).await.unwrap();
    assert_eq!(
        first_page
            .sessions()
            .iter()
            .map(session::SessionSummary::id)
            .collect::<Vec<_>>(),
        [first_id, second_id]
    );
    assert!(first_page.has_more());

    let second_page = repository
        .list_session_summaries(Some(second_id), 2)
        .await
        .unwrap();
    assert_eq!(
        second_page
            .sessions()
            .iter()
            .map(session::SessionSummary::id)
            .collect::<Vec<_>>(),
        [third_id]
    );
    assert!(!second_page.has_more());

    let unknown_cursor = repository
        .list_session_summaries(Some(SessionId::new().unwrap()), 2)
        .await
        .unwrap_err();
    assert_eq!(unknown_cursor.kind(), ErrorKind::Conflict);

    let zero_limit = repository
        .list_session_summaries(None, 0)
        .await
        .unwrap_err();
    assert_eq!(zero_limit.kind(), ErrorKind::Conflict);

    let oversized_limit = repository
        .list_session_summaries(None, session::MAX_SESSION_LIST_PAGE_SESSIONS + 1)
        .await
        .unwrap_err();
    assert_eq!(oversized_limit.kind(), ErrorKind::Conflict);
}

#[tokio::test]
async fn closed_pool_is_a_database_error() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    repository.pool_for_test().close().await;

    let error = repository
        .load_session(SessionId::new().unwrap())
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Database);
    assert!(std::error::Error::source(&error).is_some());
}

#[tokio::test]
async fn assistant_response_replays_and_survives_repository_reload() {
    let database = TempDatabase::new();
    let session_id = SessionId::new().unwrap();
    let request_id = RequestId::new().unwrap();
    let command_identity = CommandIdentity::from_bytes([9; 32]);
    {
        let repository = SqliteSessionRepository::connect(&database.url())
            .await
            .unwrap();
        let session = Session::new(
            session_id,
            ProjectId::new().unwrap(),
            Timestamp::from_unix_timestamp(1).unwrap(),
        )
        .unwrap();
        repository.create_session(session).await.unwrap();
        repository
            .append_idempotent_event(
                session_id,
                session::IdempotencyKey::new(request_id, command_identity),
                session::EventInput::new(
                    Timestamp::from_unix_timestamp(2).unwrap(),
                    event_log::EventPayload::Message {
                        content: "hello".into(),
                    },
                )
                .unwrap(),
            )
            .await
            .unwrap();
        let input = session::EventInput::new(
            Timestamp::from_unix_timestamp(3).unwrap(),
            event_log::EventPayload::AssistantResponse(
                event_log::AssistantResponse::try_new(request_id, "world").unwrap(),
            ),
        )
        .unwrap();
        let first = repository
            .append_assistant_response_event(session_id, request_id, input.clone())
            .await
            .unwrap();
        let replay = repository
            .append_assistant_response_event(session_id, request_id, input)
            .await
            .unwrap();
        assert!(!first.replayed());
        assert!(replay.replayed());
        assert_eq!(first.event(), replay.event());
    }
    let repository = SqliteSessionRepository::connect(&database.url())
        .await
        .unwrap();
    let recovered = repository
        .load_assistant_response_event(session_id, request_id)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        recovered.payload(),
        event_log::EventPayload::AssistantResponse(response)
            if response.request_id() == request_id && response.content() == "world"
    ));
    assert_eq!(
        repository
            .load_session(session_id)
            .await
            .unwrap()
            .unwrap()
            .events()
            .len(),
        3
    );
}

#[tokio::test]
async fn independent_repositories_concurrently_reserve_one_execution_attempt() {
    let database = TempDatabase::new();
    let first_repository = SqliteSessionRepository::connect(&database.url())
        .await
        .unwrap();
    let second_repository = SqliteSessionRepository::connect(&database.url())
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let request_id = RequestId::new().unwrap();
    let key = session::IdempotencyKey::new(request_id, CommandIdentity::from_bytes([12; 32]));
    first_repository
        .create_session(
            Session::new(
                session_id,
                ProjectId::new().unwrap(),
                Timestamp::from_unix_timestamp(1).unwrap(),
            )
            .unwrap(),
        )
        .await
        .unwrap();

    let (first, second) = tokio::join!(
        first_repository.reserve_execution_attempt(session_id, key),
        second_repository.reserve_execution_attempt(session_id, key),
    );
    let first = first.unwrap();
    let second = second.unwrap();
    assert_ne!(first, second);
    assert!(matches!(
        [first, second],
        [
            session::ExecutionAttemptReservation::New,
            session::ExecutionAttemptReservation::Existing
        ] | [
            session::ExecutionAttemptReservation::Existing,
            session::ExecutionAttemptReservation::New
        ]
    ));
}

#[tokio::test]
async fn execution_attempt_identity_mismatch_conflicts() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let request_id = RequestId::new().unwrap();
    repository
        .create_session(
            Session::new(
                session_id,
                ProjectId::new().unwrap(),
                Timestamp::from_unix_timestamp(1).unwrap(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    repository
        .reserve_execution_attempt(
            session_id,
            session::IdempotencyKey::new(request_id, CommandIdentity::from_bytes([12; 32])),
        )
        .await
        .unwrap();
    let error = repository
        .reserve_execution_attempt(
            session_id,
            session::IdempotencyKey::new(request_id, CommandIdentity::from_bytes([13; 32])),
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
}

#[tokio::test]
async fn execution_result_must_match_its_reserved_request_and_identity() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let reserved_request_id = RequestId::new().unwrap();
    let reserved_identity = CommandIdentity::from_bytes([12; 32]);
    repository
        .create_session(
            Session::new(
                session_id,
                ProjectId::new().unwrap(),
                Timestamp::from_unix_timestamp(1).unwrap(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    repository
        .reserve_execution_attempt(
            session_id,
            session::IdempotencyKey::new(reserved_request_id, reserved_identity),
        )
        .await
        .unwrap();
    let mismatched_result = event_log::ExecutionResult::try_new(
        RequestId::new().unwrap(),
        CommandIdentity::from_bytes([13; 32]),
        event_log::ExecutionOutcome::Exited { code: Some(0) },
        None,
        None,
        false,
        false,
    )
    .unwrap();
    let input = session::EventInput::new(
        Timestamp::from_unix_timestamp(2).unwrap(),
        event_log::EventPayload::ExecutionResult(mismatched_result),
    )
    .unwrap();
    let error = repository
        .append_idempotent_event(
            session_id,
            session::IdempotencyKey::new(reserved_request_id, reserved_identity),
            input,
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
    assert_eq!(
        repository
            .load_session(session_id)
            .await
            .unwrap()
            .unwrap()
            .events()
            .len(),
        1
    );
}

#[tokio::test]
async fn independent_repositories_concurrently_replay_one_assistant_response() {
    let database = TempDatabase::new();
    let first_repository = SqliteSessionRepository::connect(&database.url())
        .await
        .unwrap();
    let second_repository = SqliteSessionRepository::connect(&database.url())
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let request_id = RequestId::new().unwrap();
    first_repository
        .create_session(
            Session::new(
                session_id,
                ProjectId::new().unwrap(),
                Timestamp::from_unix_timestamp(1).unwrap(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    first_repository
        .append_idempotent_event(
            session_id,
            session::IdempotencyKey::new(request_id, CommandIdentity::from_bytes([11; 32])),
            session::EventInput::new(
                Timestamp::from_unix_timestamp(2).unwrap(),
                event_log::EventPayload::Message {
                    content: "hello".into(),
                },
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let input = session::EventInput::new(
        Timestamp::from_unix_timestamp(3).unwrap(),
        event_log::EventPayload::AssistantResponse(
            event_log::AssistantResponse::try_new(request_id, "world").unwrap(),
        ),
    )
    .unwrap();

    let (first, second) = tokio::join!(
        first_repository.append_assistant_response_event(session_id, request_id, input.clone()),
        second_repository.append_assistant_response_event(session_id, request_id, input),
    );
    let first = first.unwrap();
    let second = second.unwrap();

    assert_ne!(first.replayed(), second.replayed());
    assert_eq!(first.event(), second.event());
    assert_eq!(
        first_repository
            .load_session(session_id)
            .await
            .unwrap()
            .unwrap()
            .events()
            .len(),
        3
    );
}

#[tokio::test]
async fn queue_worker_lease_allows_only_one_live_owner() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let first_id = session::QueueWorkerId::new("worker-a").unwrap();
    let second_id = session::QueueWorkerId::new("worker-b").unwrap();
    let now = Timestamp::now_utc();
    let lease_until = Timestamp::from_unix_timestamp(now.unix_timestamp() + 300).unwrap();

    let first = repository
        .acquire_queue_worker(first_id.clone(), lease_until)
        .await
        .unwrap()
        .expect("first worker owns the slot");
    assert!(
        repository
            .acquire_queue_worker(second_id.clone(), lease_until)
            .await
            .unwrap()
            .is_none()
    );
    repository.release_queue_worker(first).await.unwrap();
    assert!(
        repository
            .acquire_queue_worker(second_id, lease_until)
            .await
            .unwrap()
            .is_some()
    );
}

fn queue_message_fixture(
    session_id: SessionId,
    content: &str,
    identity_tag: u8,
) -> (session::IdempotencyKey, session::QueueEnqueueRequest) {
    let key = session::IdempotencyKey::new(
        RequestId::new().unwrap(),
        CommandIdentity::from_bytes([identity_tag; 32]),
    );
    let item_id = session::QueueItemId::new().unwrap();
    let payload = session::QueueItemPayload::message(content).unwrap();
    let request = session::QueueEnqueueRequest::new(item_id, session_id, payload);
    (key, request)
}

#[tokio::test]
async fn queue_enqueue_is_idempotent_by_request_id() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let (key, request) = queue_message_fixture(session_id, "hello", 1);
    let first = repository
        .enqueue_or_load_queue_item(key, request.clone())
        .await
        .unwrap();
    assert!(!first.replayed());
    let second = repository
        .enqueue_or_load_queue_item(key, request)
        .await
        .unwrap();
    assert!(second.replayed());
    assert_eq!(first.item(), second.item());
}

#[tokio::test]
async fn queue_enqueue_request_reuse_with_different_identity_is_a_conflict() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let (key, request) = queue_message_fixture(session_id, "hello", 2);
    repository
        .enqueue_or_load_queue_item(key, request)
        .await
        .unwrap();
    let conflicting_key =
        session::IdempotencyKey::new(key.request_id(), CommandIdentity::from_bytes([9; 32]));
    let other_item = session::QueueEnqueueRequest::new(
        session::QueueItemId::new().unwrap(),
        session_id,
        session::QueueItemPayload::message("other").unwrap(),
    );
    let error = repository
        .enqueue_or_load_queue_item(conflicting_key, other_item)
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
}

#[tokio::test]
async fn concurrent_queue_enqueue_retries_converge_on_one_item() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let (key, request) = queue_message_fixture(session_id, "hello", 3);
    let (first, second) = tokio::join!(
        repository.enqueue_or_load_queue_item(key, request.clone()),
        repository.enqueue_or_load_queue_item(key, request),
    );
    let first = first.unwrap();
    let second = second.unwrap();
    assert_ne!(first.replayed(), second.replayed());
    assert_eq!(first.item(), second.item());
}

#[tokio::test]
async fn queue_capacity_rejects_without_partial_admission() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    for index in 0..session::MAX_QUEUE_WAITING_ITEMS {
        let key = session::IdempotencyKey::new(
            RequestId::new().unwrap(),
            CommandIdentity::from_bytes([index as u8; 32]),
        );
        let request = session::QueueEnqueueRequest::new(
            session::QueueItemId::new().unwrap(),
            session_id,
            session::QueueItemPayload::message("x").unwrap(),
        );
        repository
            .enqueue_or_load_queue_item(key, request)
            .await
            .unwrap();
    }
    let (key, request) = queue_message_fixture(session_id, "x", 250);
    let error = repository
        .enqueue_or_load_queue_item(key, request)
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Resource);
    let page = repository.list_queue_items(None, 128).await.unwrap();
    assert_eq!(page.items().len(), 128);
    assert!(page.has_more());
}

#[tokio::test]
async fn queue_list_orders_items_by_position() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let mut expected_ids = Vec::new();
    for index in 0_u8..3 {
        let (key, request) = queue_message_fixture(session_id, &format!("m{index}"), 10 + index);
        let result = repository
            .enqueue_or_load_queue_item(key, request)
            .await
            .unwrap();
        expected_ids.push(result.item().summary().id());
    }
    let page = repository.list_queue_items(None, 10).await.unwrap();
    let listed_ids: Vec<_> = page.items().iter().map(|item| item.id()).collect();
    assert_eq!(listed_ids, expected_ids);
    assert_eq!(page.cursor().value(), 3);
    assert!(!page.has_more());
}

#[tokio::test]
async fn queue_list_rejects_an_invalid_page_size() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let too_small = repository.list_queue_items(None, 0).await.unwrap_err();
    assert_eq!(too_small.kind(), ErrorKind::Conflict);
    let too_large = repository
        .list_queue_items(None, session::MAX_QUEUE_LIST_PAGE_ITEMS + 1)
        .await
        .unwrap_err();
    assert_eq!(too_large.kind(), ErrorKind::Conflict);
}

#[tokio::test]
async fn queue_edit_rejects_a_stale_revision_without_changing_state() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let (key, request) = queue_message_fixture(session_id, "hello", 20);
    let enqueued = repository
        .enqueue_or_load_queue_item(key, request)
        .await
        .unwrap();
    let summary = enqueued.item().summary();
    let item_id = summary.id();
    let queue_revision = summary.queue_revision();
    let item_revision = summary.item_revision();

    let moved = repository
        .apply_queue_edit(
            item_id,
            queue_revision,
            item_revision,
            session::QueueEditOperation::Move {
                position: session::QueuePosition::new(5).unwrap(),
            },
        )
        .await
        .unwrap();
    assert_eq!(moved.item().state(), session::QueueItemState::Queued);

    let error = repository
        .apply_queue_edit(
            item_id,
            queue_revision,
            item_revision,
            session::QueueEditOperation::Cancel,
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);

    let page = repository.list_queue_items(None, 10).await.unwrap();
    assert_eq!(
        page.items().first().unwrap().state(),
        session::QueueItemState::Queued
    );
}

#[tokio::test]
async fn relative_queue_move_uses_anchor_ordering() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let mut items = Vec::new();
    for index in 0_u8..3 {
        let (key, request) = queue_message_fixture(session_id, &format!("m{index}"), 40 + index);
        items.push(
            repository
                .enqueue_or_load_queue_item(key, request)
                .await
                .unwrap(),
        );
    }
    let first = items.first().expect("three queue items");
    let target = items.last().expect("three queue items").item().summary();
    let moved = repository
        .apply_queue_edit(
            first.item().summary().id(),
            target.queue_revision(),
            first.item().summary().item_revision(),
            session::QueueEditOperation::MoveRelative {
                anchor: session::QueueMoveAnchor::Before(target.id()),
            },
        )
        .await
        .unwrap();
    assert!(moved.item().position() < target.position());
}

#[tokio::test]
async fn queue_claim_and_fenced_completion() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let (key, request) = queue_message_fixture(session_id, "hello", 30);
    repository
        .enqueue_or_load_queue_item(key, request)
        .await
        .unwrap();

    let worker = session::QueueWorkerId::new("worker-1").unwrap();
    let lease_until = Timestamp::from_unix_timestamp(1000).unwrap();
    let claim = repository
        .claim_next_queue_item(worker, lease_until)
        .await
        .unwrap()
        .unwrap();
    let item_id = claim.item().summary().id();

    let stale_fence = session::QueueLeaseFence::new(claim.fence().value() + 1).unwrap();
    let error = repository
        .complete_queue_claim(
            item_id,
            stale_fence,
            session::QueueCompletionOutcome::Succeeded {
                terminal_event_sequence: 1,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);

    let change = repository
        .complete_queue_claim(
            item_id,
            claim.fence(),
            session::QueueCompletionOutcome::Succeeded {
                terminal_event_sequence: 1,
            },
        )
        .await
        .unwrap();
    assert_eq!(change.item().state(), session::QueueItemState::Succeeded);

    let again = repository
        .complete_queue_claim(
            item_id,
            claim.fence(),
            session::QueueCompletionOutcome::Succeeded {
                terminal_event_sequence: 1,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(again.kind(), ErrorKind::Conflict);
}

#[tokio::test]
async fn recover_expired_claims_requeues_messages_and_marks_executes_unknown() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let (message_key, message_request) = queue_message_fixture(session_id, "hello", 40);
    repository
        .enqueue_or_load_queue_item(message_key, message_request)
        .await
        .unwrap();

    let execute_payload = session::QueueExecutePayload::try_new(
        "workspace",
        "revision",
        "program",
        vec!["--flag".to_owned()],
        None,
        std::collections::BTreeMap::new(),
        1000,
        1024,
    )
    .unwrap();
    let execute_key = session::IdempotencyKey::new(
        RequestId::new().unwrap(),
        CommandIdentity::from_bytes([41; 32]),
    );
    let execute_request = session::QueueEnqueueRequest::new(
        session::QueueItemId::new().unwrap(),
        session_id,
        session::QueueItemPayload::Execute(execute_payload),
    );
    repository
        .enqueue_or_load_queue_item(execute_key, execute_request)
        .await
        .unwrap();

    let worker = session::QueueWorkerId::new("worker-1").unwrap();
    let lease_until = Timestamp::from_unix_timestamp(100).unwrap();
    let message_claim = repository
        .claim_next_queue_item(worker.clone(), lease_until)
        .await
        .unwrap()
        .unwrap();
    let execute_claim = repository
        .claim_next_queue_item(worker, lease_until)
        .await
        .unwrap()
        .unwrap();

    let now = Timestamp::from_unix_timestamp(200).unwrap();
    let changes = repository.recover_expired_queue_claims(now).await.unwrap();
    assert_eq!(changes.len(), 2);

    let page = repository.list_queue_items(None, 10).await.unwrap();
    let states: std::collections::BTreeMap<_, _> = page
        .items()
        .iter()
        .map(|item| (item.id(), item.state()))
        .collect();
    assert_eq!(
        states.get(&message_claim.item().summary().id()).copied(),
        Some(session::QueueItemState::Queued)
    );
    assert_eq!(
        states.get(&execute_claim.item().summary().id()).copied(),
        Some(session::QueueItemState::Unknown)
    );

    // Recovered items are gone from the running set, so a second sweep at the
    // same instant finds nothing left to recover.
    assert!(
        repository
            .recover_expired_queue_claims(now)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn queue_changes_after_returns_an_ordered_page() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let (key, request) = queue_message_fixture(session_id, "hello", 50);
    let enqueued = repository
        .enqueue_or_load_queue_item(key, request)
        .await
        .unwrap();

    let result = repository
        .queue_changes_after(session::QueueChangeSequence::new(0), 10)
        .await
        .unwrap();
    let session::QueueChangesResult::Page(page) = result else {
        panic!("expected a bounded page");
    };
    assert_eq!(page.changes().len(), 1);
    assert_eq!(
        page.changes().first().unwrap().item().id(),
        enqueued.item().summary().id()
    );
    assert!(!page.has_more());
}

#[tokio::test]
async fn queue_changes_after_rejects_an_invalid_page_size() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let error = repository
        .queue_changes_after(session::QueueChangeSequence::new(0), 0)
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
}

#[tokio::test]
async fn queue_changes_after_reports_snapshot_required_past_retention() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    for index in 0..300_u16 {
        let identity_tag = u8::try_from(index % 200 + 1).unwrap();
        let (key, request) = queue_message_fixture(session_id, &format!("m{index}"), identity_tag);
        repository
            .enqueue_or_load_queue_item(key, request)
            .await
            .unwrap();
    }
    let result = repository
        .queue_changes_after(session::QueueChangeSequence::new(0), 10)
        .await
        .unwrap();
    assert!(matches!(
        result,
        session::QueueChangesResult::SnapshotRequired
    ));
}

#[tokio::test]
async fn queue_change_pruning_evicts_stale_edit_receipts_without_fk_errors() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let session_id = SessionId::new().unwrap();
    let (key, request) = queue_message_fixture(session_id, "hello", 1);
    let enqueued = repository
        .enqueue_or_load_queue_item(key, request)
        .await
        .unwrap();
    let summary = enqueued.item().summary();

    // Commit an edit pointing `queue_edit_receipts` at an early `change_sequence`,
    // then drive the change feed past retention so that sequence gets pruned.
    let edit_key = session::IdempotencyKey::new(
        RequestId::new().unwrap(),
        CommandIdentity::from_bytes([9; 32]),
    );
    let change = repository
        .apply_queue_edit_idempotent(
            edit_key,
            summary.id(),
            summary.queue_revision(),
            summary.item_revision(),
            session::QueueEditOperation::Move {
                position: session::QueuePosition::new(1).unwrap(),
            },
        )
        .await
        .unwrap();
    let receipt_change_sequence = i64::try_from(change.sequence().value()).unwrap();

    for index in 0..400_u16 {
        let identity_tag = u8::try_from(index % 200 + 1).unwrap();
        let (key, request) = queue_message_fixture(session_id, &format!("m{index}"), identity_tag);
        repository
            .enqueue_or_load_queue_item(key, request)
            .await
            .unwrap();
    }

    // The pruned change_sequence must not resolve a replay of the same key,
    // and no dangling FK reference into queue_changes should remain.
    let pool = repository.pool_for_test();
    let orphaned: i64 = sqlx::query_scalar!(
        "SELECT COUNT(*) AS \"count!: i64\" FROM queue_edit_receipts r
         WHERE NOT EXISTS (
             SELECT 1 FROM queue_changes c WHERE c.change_sequence = r.change_sequence
         )"
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(orphaned, 0, "no queue_edit_receipts row may dangle");

    let remaining: i64 = sqlx::query_scalar!(
        "SELECT COUNT(*) AS \"count!: i64\" FROM queue_changes WHERE change_sequence = ?",
        receipt_change_sequence
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(remaining, 0, "the old change should have been pruned");
}
