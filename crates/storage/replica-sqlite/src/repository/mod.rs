use crate::migration::migrator;
use crate::rows::{
    ReplicaEventRow, database_error, ensure_session_id, event_log_error, id_from_bytes,
    row_to_event,
};
use crate::{Error, ErrorKind};
use base::BoxFuture;
use event_log::{EventLog, LogEvent};
use id_base::Id;
use replica::ReplicaStore;
use storage_base::{SqlitePool, sqlx};

pub struct SqliteReplicaStore {
    pool: SqlitePool,
}

impl SqliteReplicaStore {
    pub async fn connect(database_url: &str) -> Result<Self, Error> {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .after_connect(|connection, _| {
                Box::pin(async move {
                    sqlx::query!("PRAGMA foreign_keys = ON")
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
        let metadata = sqlx::query!("SELECT session_id FROM replica_metadata WHERE singleton = 1")
            .fetch_optional(&self.pool)
            .await
            .map_err(database_error)?;
        let Some(metadata) = metadata else {
            return Ok(Vec::new());
        };
        let stored_session_id = id_from_bytes(&metadata.session_id)?;
        ensure_session_id(stored_session_id, session_id)?;

        let rows = sqlx::query_as!(
            ReplicaEventRow,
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

        let session_id_bytes = session_id.as_bytes().to_vec();
        sqlx::query!(
            "INSERT INTO replica_metadata (singleton, session_id)
             VALUES (1, ?)
             ON CONFLICT(singleton) DO NOTHING",
            session_id_bytes
        )
        .execute(&mut *transaction)
        .await
        .map_err(database_error)?;

        let metadata = sqlx::query!("SELECT session_id FROM replica_metadata WHERE singleton = 1")
            .fetch_one(&mut *transaction)
            .await
            .map_err(database_error)?;
        let stored_session_id = id_from_bytes(&metadata.session_id)?;
        ensure_session_id(stored_session_id, session_id)?;

        let existing_rows = sqlx::query_as!(
            ReplicaEventRow,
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
            let sequence = i64::try_from(event.sequence()).map_err(|_| {
                replica_sqlite_err!(InvalidData, "event sequence exceeds SQLite range",)
            })?;
            let event_id = event.event_id().as_bytes().to_vec();
            let occurred_seconds = event.occurred_at().unix_timestamp();
            let occurred_nanos = i64::from(event.occurred_at().nanosecond());
            let previous_hash = event.previous_hash().map(|hash| hash.as_bytes().to_vec());
            let event_hash = event.hash().as_bytes().to_vec();
            let kind = event.payload().kind().to_owned();
            let body = event.payload().body().to_owned();
            sqlx::query!(
                "INSERT INTO replica_events
                 (replica_ref, sequence, event_id, occurred_seconds, occurred_nanos,
                  previous_hash, event_hash, kind, body)
                 VALUES (1, ?, ?, ?, ?, ?, ?, ?, ?)",
                sequence,
                event_id,
                occurred_seconds,
                occurred_nanos,
                previous_hash,
                event_hash,
                kind,
                body,
            )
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
