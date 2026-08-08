#![forbid(unsafe_code)]

use base::BoxFuture;
use event_log::{EventHash, EventLog, EventPayload, LogEvent};
use id_base::Id;
use replica::ReplicaStore;
use storage_base::{SqlitePool, prelude::Row, sqlx};
use time_base::Timestamp;

error_base::define_error!(
    Error,
    ErrorKind,
    replica_sqlite_err {
        Database,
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
pub struct SqliteReplicaStore {
    pool: SqlitePool,
}

impl SqliteReplicaStore {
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
        let store = Self { pool };
        store.migrate().await?;
        Ok(store)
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

    pub async fn load_events(&self, session_id: Id) -> Result<Vec<LogEvent>, Error> {
        let metadata = sqlx::query("SELECT session_id FROM replica_metadata WHERE singleton = 1")
            .fetch_optional(&self.pool)
            .await
            .map_err(database_error)?;
        let Some(metadata) = metadata else {
            return Ok(Vec::new());
        };
        let stored_session_id = id_from_bytes(
            &metadata
                .try_get::<Vec<u8>, _>("session_id")
                .map_err(database_error)?,
        )?;
        ensure_session_id(stored_session_id, session_id)?;

        let rows = sqlx::query(
            "SELECT sequence, event_id, occurred_seconds, occurred_nanos,
                    previous_hash, event_hash, kind, body
             FROM replica_events ORDER BY sequence ASC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(database_error)?;

        let events: Vec<_> = rows
            .into_iter()
            .map(|row| row_to_event(session_id, &row))
            .collect::<Result<_, _>>()?;
        EventLog::from_events(session_id, events.clone()).map_err(event_log_error)?;
        Ok(events)
    }

    pub async fn append_events(&self, session_id: Id, events: Vec<LogEvent>) -> Result<(), Error> {
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        if events.is_empty() {
            return Ok(());
        }

        sqlx::query(
            "INSERT INTO replica_metadata (singleton, session_id)
             VALUES (1, ?)
             ON CONFLICT(singleton) DO NOTHING",
        )
        .bind(session_id.as_bytes().as_slice())
        .execute(&mut *transaction)
        .await
        .map_err(database_error)?;

        let metadata = sqlx::query("SELECT session_id FROM replica_metadata WHERE singleton = 1")
            .fetch_one(&mut *transaction)
            .await
            .map_err(database_error)?;
        let stored_session_id = id_from_bytes(
            &metadata
                .try_get::<Vec<u8>, _>("session_id")
                .map_err(database_error)?,
        )?;
        ensure_session_id(stored_session_id, session_id)?;

        let existing_rows = sqlx::query(
            "SELECT sequence, event_id, occurred_seconds, occurred_nanos,
                    previous_hash, event_hash, kind, body
             FROM replica_events ORDER BY sequence ASC",
        )
        .fetch_all(&mut *transaction)
        .await
        .map_err(database_error)?;
        let existing_events: Vec<_> = existing_rows
            .into_iter()
            .map(|row| row_to_event(session_id, &row))
            .collect::<Result<_, _>>()?;
        let mut log = EventLog::new(session_id);
        if !existing_events.is_empty() {
            log = EventLog::from_events(session_id, existing_events).map_err(event_log_error)?;
        }

        let mut new_events = Vec::new();
        for event in events {
            if event.session_id() != session_id {
                return Err(replica_sqlite_err!(
                    InvalidData,
                    "event belongs to another session",
                ));
            }
            if log
                .append_verified(event.clone())
                .map_err(event_log_error)?
            {
                new_events.push(event);
            }
        }

        for event in new_events {
            sqlx::query(
                "INSERT INTO replica_events
                 (replica_ref, sequence, event_id, occurred_seconds, occurred_nanos,
                  previous_hash, event_hash, kind, body)
                 VALUES (1, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(i64::try_from(event.sequence()).map_err(|_| {
                replica_sqlite_err!(InvalidData, "event sequence exceeds SQLite range",)
            })?)
            .bind(event.event_id().as_bytes().as_slice())
            .bind(event.occurred_at().unix_timestamp())
            .bind(i64::from(event.occurred_at().nanosecond()))
            .bind(event.previous_hash().map(|hash| hash.as_bytes().to_vec()))
            .bind(event.hash().as_bytes().to_vec())
            .bind(event.payload().kind())
            .bind(event.payload().body())
            .execute(&mut *transaction)
            .await
            .map_err(|error| {
                replica_sqlite_err!(Conflict, "replica event already exists", error,)
            })?;
        }
        transaction.commit().await.map_err(database_error)
    }
}

impl ReplicaStore for SqliteReplicaStore {
    type Error = Error;

    fn load<'a>(&'a self, session_id: Id) -> BoxFuture<'a, Result<Vec<LogEvent>, Self::Error>> {
        Box::pin(self.load_events(session_id))
    }

    fn append<'a>(
        &'a self,
        session_id: Id,
        events: Vec<LogEvent>,
    ) -> BoxFuture<'a, Result<(), Self::Error>> {
        Box::pin(self.append_events(session_id, events))
    }
}

fn row_to_event(session_id: Id, row: &sqlx::sqlite::SqliteRow) -> Result<LogEvent, Error> {
    let sequence = row
        .try_get::<i64, _>("sequence")
        .map_err(database_error)?
        .try_into()
        .map_err(|_| replica_sqlite_err!(InvalidData, "event sequence is negative"))?;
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
    Ok(LogEvent::from_storage(
        session_id,
        sequence,
        event_id,
        occurred_at,
        previous_hash,
        hash,
        payload,
    ))
}

fn id_from_bytes(bytes: &[u8]) -> Result<Id, Error> {
    Id::from_slice(bytes)
        .map_err(|error| replica_sqlite_err!(InvalidData, "identifier is not a UUID", error,))
}

fn timestamp_from_columns(seconds: i64, nanos: i64) -> Result<Timestamp, Error> {
    let nanos = u32::try_from(nanos)
        .map_err(|_| replica_sqlite_err!(InvalidData, "timestamp nanoseconds are invalid"))?;
    Timestamp::from_unix_timestamp(seconds)
        .and_then(|timestamp| timestamp.replace_nanosecond(nanos))
        .map_err(|error| replica_sqlite_err!(InvalidData, "timestamp is invalid", error,))
}

fn database_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    replica_sqlite_err!(Database, "SQLite operation failed", error,)
}

fn event_log_error(error: event_log::Error) -> Error {
    replica_sqlite_err!(InvalidData, "event log data is invalid", error,)
}

fn ensure_session_id(stored: Id, requested: Id) -> Result<(), Error> {
    if stored != requested {
        return Err(replica_sqlite_err!(
            Conflict,
            "requested replica session does not belong to this database",
        ));
    }
    Ok(())
}

pub mod prelude {
    pub use crate::{Error, ErrorKind, SqliteReplicaStore};
}

pub mod re_exports {
    pub use storage_base::SqlitePool;
}

#[cfg(test)]
mod tests {
    use super::*;
    use event_log::EventLog;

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
        store
            .append_events(session_id, log.events().to_vec())
            .await
            .unwrap();
        let loaded = store.load_events(session_id).await.unwrap();
        assert_eq!(loaded, log.events());
        let replica = replica::Replica::from_events(session_id, loaded).unwrap();
        assert_eq!(replica.snapshot().messages, vec!["hello"]);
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
            sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(versions, vec![1, 2]);
        let index_count: i64 = sqlx::query_scalar(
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
        let foreign_keys: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(foreign_keys, 1);

        let event_columns: Vec<String> =
            sqlx::query_scalar("SELECT name FROM pragma_table_info('replica_events')")
                .fetch_all(store.pool())
                .await
                .unwrap();
        assert!(!event_columns.iter().any(|column| column == "session_id"));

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
        let delete = sqlx::query("DELETE FROM replica_metadata")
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
}
