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

    repository.create_session(session.clone()).await.unwrap();
    let loaded = repository.load_session(session_id).await.unwrap().unwrap();
    assert_eq!(loaded.snapshot(), session.snapshot());
    assert_eq!(loaded.events().last().unwrap().sequence(), 3);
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
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(versions, vec![1, 2]);
    let index_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master
             WHERE type = 'index' AND name = 'session_events_occurred_at'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(index_count, 1);
}

#[tokio::test]
async fn enables_foreign_keys_and_uses_single_session_schema() {
    let repository = SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let foreign_keys: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(repository.pool())
        .await
        .unwrap();
    assert_eq!(foreign_keys, 1);

    let event_columns: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('session_events')")
            .fetch_all(repository.pool())
            .await
            .unwrap();
    assert!(!event_columns.iter().any(|column| column == "session_id"));

    let session = Session::new(
        Id::new_v4(),
        ProjectId::new_v4(),
        Timestamp::from_unix_timestamp(10).unwrap(),
    )
    .unwrap();
    repository.create_session(session.clone()).await.unwrap();
    let delete = sqlx::query("DELETE FROM session_metadata")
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
