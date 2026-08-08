#![forbid(unsafe_code)]

use base::BoxFuture;
use event_log::{EventHash, EventLog, EventPayload, LogEvent};
use id_base::Id;
use session::{EventInput, Session, SessionId, SessionRepository};
use storage_base::{SqlitePool, prelude::Row, sqlx};
use time_base::Timestamp;

error_base::define_error!(
    Error,
    ErrorKind,
    session_sqlite_err {
        Database,
        NotFound,
        InvalidData,
        Conflict
    }
);

fn migrator() -> sqlx::migrate::Migrator {
    use std::borrow::Cow;

    sqlx::migrate::Migrator {
        migrations: Cow::Owned(vec![
            sqlx::migrate::Migration::new(
                1,
                Cow::Borrowed("initial"),
                sqlx::migrate::MigrationType::Simple,
                Cow::Borrowed(include_str!("../migrations/0001_initial.sql")),
                false,
            ),
            sqlx::migrate::Migration::new(
                2,
                Cow::Borrowed("event_time_index"),
                sqlx::migrate::MigrationType::Simple,
                Cow::Borrowed(include_str!("../migrations/0002_event_time_index.sql")),
                false,
            ),
        ]),
        ..sqlx::migrate::Migrator::DEFAULT
    }
}

#[derive(Clone)]
pub struct SqliteSessionRepository {
    pool: SqlitePool,
}

impl SqliteSessionRepository {
    pub async fn connect(database_url: &str) -> Result<Self, Error> {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .after_connect(|connection, _| {
                Box::pin(async move {
                    sqlx::query("PRAGMA foreign_keys = ON")
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect(database_url)
            .await
            .map_err(database_error)?;
        let repository = Self { pool };
        repository.migrate().await?;
        Ok(repository)
    }

    pub fn from_pool(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub async fn migrate(&self) -> Result<(), Error> {
        migrator().run(&self.pool).await.map_err(database_error)
    }

    pub async fn create_session(&self, session: Session) -> Result<(), Error> {
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        EventLog::from_events(session.id(), session.events().to_vec()).map_err(event_log_error)?;
        sqlx::query(
            "INSERT INTO session_metadata
             (singleton, session_id, project_id, created_seconds, created_nanos, status)
             VALUES (1, ?, ?, ?, ?, ?)",
        )
        .bind(session.id().as_bytes().as_slice())
        .bind(session.project_id().as_bytes().as_slice())
        .bind(session.created_at().unix_timestamp())
        .bind(i64::from(session.created_at().nanosecond()))
        .bind(session.status().as_str())
        .execute(&mut *transaction)
        .await
        .map_err(|error| {
            session_sqlite_err!(
                Conflict,
                "session already exists or could not be created",
                error,
            )
        })?;

        for event in session.events() {
            insert_event(&mut transaction, event).await?;
        }
        transaction.commit().await.map_err(database_error)
    }

    pub async fn load_session(&self, session_id: SessionId) -> Result<Option<Session>, Error> {
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        let session = load_session_from(&mut transaction, session_id).await?;
        transaction.rollback().await.map_err(database_error)?;
        Ok(session)
    }

    pub async fn append_event(
        &self,
        session_id: SessionId,
        input: EventInput,
    ) -> Result<Session, Error> {
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        let mut session = load_session_from(&mut transaction, session_id)
            .await?
            .ok_or_else(|| session_sqlite_err!(NotFound, "session does not exist"))?;
        let event = session.append(input).map_err(session_error)?;
        insert_event(&mut transaction, &event).await?;
        sqlx::query("UPDATE session_metadata SET status = ? WHERE singleton = 1")
            .bind(session.status().as_str())
            .execute(&mut *transaction)
            .await
            .map_err(database_error)?;
        transaction.commit().await.map_err(database_error)?;
        Ok(session)
    }
}

impl SessionRepository for SqliteSessionRepository {
    type Error = Error;

    fn create<'a>(&'a self, session: Session) -> BoxFuture<'a, Result<(), Self::Error>> {
        Box::pin(self.create_session(session))
    }

    fn load<'a>(
        &'a self,
        session_id: SessionId,
    ) -> BoxFuture<'a, Result<Option<Session>, Self::Error>> {
        Box::pin(self.load_session(session_id))
    }

    fn append<'a>(
        &'a self,
        session_id: SessionId,
        input: EventInput,
    ) -> BoxFuture<'a, Result<Session, Self::Error>> {
        Box::pin(self.append_event(session_id, input))
    }
}

async fn load_session_from(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: SessionId,
) -> Result<Option<Session>, Error> {
    let Some(row) = sqlx::query(
        "SELECT session_id, project_id, created_seconds, created_nanos, status
         FROM session_metadata WHERE singleton = 1",
    )
    .fetch_optional(&mut **transaction)
    .await
    .map_err(database_error)?
    else {
        return Ok(None);
    };

    let stored_session_id = id_from_bytes(
        &row.try_get::<Vec<u8>, _>("session_id")
            .map_err(database_error)?,
    )?;
    if stored_session_id != session_id {
        return Err(session_sqlite_err!(
            Conflict,
            "requested session does not belong to this database",
        ));
    }
    let project_id = id_from_bytes(
        &row.try_get::<Vec<u8>, _>("project_id")
            .map_err(database_error)?,
    )?;
    let created_at = timestamp_from_columns(
        row.try_get("created_seconds").map_err(database_error)?,
        row.try_get("created_nanos").map_err(database_error)?,
    )?;
    let stored_status = row.try_get::<String, _>("status").map_err(database_error)?;

    let rows = sqlx::query(
        "SELECT sequence, event_id, occurred_seconds, occurred_nanos,
                previous_hash, event_hash, kind, body
         FROM session_events ORDER BY sequence ASC",
    )
    .fetch_all(&mut **transaction)
    .await
    .map_err(database_error)?;

    let mut events = Vec::with_capacity(rows.len());
    for row in rows {
        let sequence = row
            .try_get::<i64, _>("sequence")
            .map_err(database_error)?
            .try_into()
            .map_err(|_| session_sqlite_err!(InvalidData, "event sequence is negative"))?;
        let event_id = id_from_bytes(
            &row.try_get::<Vec<u8>, _>("event_id")
                .map_err(database_error)?,
        )?;
        let occurred_at = timestamp_from_columns(
            row.try_get("occurred_seconds").map_err(database_error)?,
            row.try_get("occurred_nanos").map_err(database_error)?,
        )?;
        let previous_hash = row
            .try_get::<Option<Vec<u8>>, _>("previous_hash")
            .map_err(database_error)?
            .map(|bytes| EventHash::from_bytes(&bytes))
            .transpose()
            .map_err(event_log_error)?;
        let hash = EventHash::from_bytes(
            &row.try_get::<Vec<u8>, _>("event_hash")
                .map_err(database_error)?,
        )
        .map_err(event_log_error)?;
        let payload = EventPayload::from_storage(
            &row.try_get::<String, _>("kind").map_err(database_error)?,
            row.try_get("body").map_err(database_error)?,
        )
        .map_err(event_log_error)?;
        events.push(LogEvent::from_storage(
            session_id,
            sequence,
            event_id,
            occurred_at,
            previous_hash,
            hash,
            payload,
        ));
    }

    let session =
        Session::from_events(session_id, project_id, created_at, events).map_err(session_error)?;
    if session.status().as_str() != stored_status {
        return Err(session_sqlite_err!(
            InvalidData,
            "session projection status does not match its event log",
        ));
    }
    Ok(Some(session))
}

async fn insert_event(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    event: &LogEvent,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO session_events
         (session_ref, sequence, event_id, occurred_seconds, occurred_nanos,
          previous_hash, event_hash, kind, body)
         VALUES (1, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(i64::try_from(event.sequence()).map_err(|_| {
        session_sqlite_err!(InvalidData, "event sequence exceeds SQLite integer range",)
    })?)
    .bind(event.event_id().as_bytes().as_slice())
    .bind(event.occurred_at().unix_timestamp())
    .bind(i64::from(event.occurred_at().nanosecond()))
    .bind(event.previous_hash().map(|hash| hash.as_bytes().to_vec()))
    .bind(event.hash().as_bytes().to_vec())
    .bind(event.payload().kind())
    .bind(event.payload().body())
    .execute(&mut **transaction)
    .await
    .map_err(database_error)?;
    Ok(())
}

fn id_from_bytes(bytes: &[u8]) -> Result<Id, Error> {
    Id::from_slice(bytes)
        .map_err(|error| session_sqlite_err!(InvalidData, "identifier is not a UUID", error,))
}

fn timestamp_from_columns(seconds: i64, nanos: i64) -> Result<Timestamp, Error> {
    let nanos = u32::try_from(nanos)
        .map_err(|_| session_sqlite_err!(InvalidData, "timestamp nanoseconds are invalid"))?;
    Timestamp::from_unix_timestamp(seconds)
        .and_then(|timestamp| timestamp.replace_nanosecond(nanos))
        .map_err(|error| session_sqlite_err!(InvalidData, "timestamp is invalid", error,))
}

fn database_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    session_sqlite_err!(Database, "SQLite operation failed", error,)
}

fn session_error(error: session::Error) -> Error {
    session_sqlite_err!(InvalidData, "session event data is invalid", error,)
}

fn event_log_error(error: event_log::Error) -> Error {
    session_sqlite_err!(InvalidData, "event log data is invalid", error,)
}

pub mod prelude {
    pub use crate::{Error, ErrorKind, SqliteSessionRepository};
}

pub mod re_exports {
    pub use storage_base::SqlitePool;
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::ProjectId;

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
}
