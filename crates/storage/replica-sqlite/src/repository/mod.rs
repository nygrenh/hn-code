use crate::prelude::*;
#[rustfmt::skip]
use crate::migration::migrator;
use crate::rows::{
    ReplicaEventRow, database_error, ensure_session_id, event_log_error, row_to_event,
    session_id_from_bytes,
};
use base::BoxFuture;
use event_log::{EventLog, LogEvent};
use id_base::SessionId;
use replica::ReplicaStore;
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use std::str::FromStr;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct SqliteReplicaStore {
    pool: SqlitePool,
}

impl SqliteReplicaStore {
    /// Opens a replica database, configures its connections, and runs all
    /// embedded migrations.
    ///
    /// # Errors
    ///
    /// Returns [`crate::ErrorKind::Database`] for malformed URLs, connection
    /// failures, migration failures, and other SQLite failures.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed input.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation is
    /// observed at connection and migration await points; SQLx drops the
    /// connection guard with the future. Migration progress already committed
    /// by SQLx remains recorded, so rerunning migration is the recovery path.
    /// The caller must provide an appropriate async runtime and deadline for
    /// this connection and migration work. No detached task is created.
    pub async fn connect(database_url: &str) -> Result<Self, Error> {
        let options = SqliteConnectOptions::from_str(database_url)
            .map_err(database_error)?
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5))
            .pragma("recursive_triggers", "ON");
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .map_err(database_error)?;
        let store = Self { pool };
        store.migrate().await?;
        Ok(store)
    }

    /// Applies all embedded migrations again, which is safe and idempotent.
    ///
    /// # Errors
    ///
    /// Returns [`crate::ErrorKind::Database`] if the connection or migration cannot
    /// be configured or applied. SQLx rolls back a failed migration.
    ///
    /// The caller owns the deadline. Cancellation releases the acquired
    /// connection and does not detach cleanup; previously committed migration
    /// steps remain recorded and can be completed by a later call. The method
    /// may wait for SQLite's configured busy timeout.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed configuration, SQLite
    /// failures, deadline expiry, or cancellation.
    pub async fn migrate(&self) -> Result<(), Error> {
        let mut connection = self.pool.acquire().await.map_err(database_error)?;
        configure_connection(&mut connection).await?;
        drop(connection);
        migrator().run(&self.pool).await.map_err(database_error)
    }

    #[cfg(test)]
    pub(crate) fn pool_for_test(&self) -> &SqlitePool {
        &self.pool
    }

    #[cfg(test)]
    pub(crate) async fn from_test_pool(pool: SqlitePool) -> Result<Self, Error> {
        let store = Self { pool };
        store.migrate().await?;
        Ok(store)
    }

    /// Loads and validates the complete persisted event prefix.
    ///
    /// This is read-only. Corrupt rows return `InvalidData`, while a session
    /// identifier for another replica returns `Conflict`.
    ///
    /// # Errors
    ///
    /// Returns `InvalidData`, `Conflict`, or `Database` for invalid rows,
    /// session mismatch, or SQLite failure.
    ///
    /// The caller owns the deadline. This read-only operation observes
    /// cancellation while querying or validating rows and leaves durable state
    /// unchanged. The complete history is materialized before success, and the
    /// pool/connection cleanup remains owned by SQLx when the future is dropped.
    ///
    /// # Panics
    ///
    /// This method does not panic for a missing or mismatched session,
    /// malformed persisted data, SQLite failure, deadline expiry, or
    /// cancellation.
    pub async fn load_events(&self, session_id: SessionId) -> Result<Vec<LogEvent>, Error> {
        let metadata = sqlx::query!("SELECT session_id FROM replica_metadata WHERE singleton = 1")
            .fetch_optional(&self.pool)
            .await
            .map_err(database_error)?;
        let Some(metadata) = metadata else {
            return Ok(Vec::new());
        };
        let stored_session_id = session_id_from_bytes(&metadata.session_id)?;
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
            .map(|row| row_to_event(session_id, row))
            .collect::<Result<_, _>>()?;
        EventLog::from_events(session_id, events.clone()).map_err(event_log_error)?;
        Ok(events)
    }

    /// Validates and atomically appends the new event prefix.
    ///
    /// Invalid batches roll back completely. Duplicate events are ignored by
    /// the log semantics; only a known database uniqueness violation is
    /// classified as `Conflict`.
    ///
    /// # Errors
    ///
    /// Returns `InvalidData` for a malformed or wrong-session event, `Conflict`
    /// for a known uniqueness violation, or `Database` for another SQLite
    /// failure.
    ///
    /// The caller owns the deadline and cancellation policy. The transaction
    /// preserves an all-or-nothing append: cancellation before commit rolls
    /// back the batch, while cancellation during commit makes the durable
    /// prefix uncertain. Reload before retrying. Events are validated and
    /// committed in sequence order, and no detached task survives cancellation.
    ///
    /// # Panics
    ///
    /// This method does not panic for an empty, malformed, wrong-session, or
    /// duplicate event batch, SQLite failure, deadline expiry, or
    /// cancellation.
    pub async fn append_events(
        &self,
        session_id: SessionId,
        events: Vec<LogEvent>,
    ) -> Result<(), Error> {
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
        let stored_session_id = session_id_from_bytes(&metadata.session_id)?;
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
            .map(|row| row_to_event(session_id, row))
            .collect::<Result<_, _>>()?;
        let mut log = EventLog::new(session_id);
        if !existing_events.is_empty() {
            log = EventLog::from_events(session_id, existing_events).map_err(event_log_error)?;
        }

        let mut new_events = Vec::new();
        for event in events {
            event.payload().validate().map_err(event_log_error)?;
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
            let sequence = i64::try_from(event.sequence()).map_err(|error| {
                replica_sqlite_err!(InvalidData, "event sequence exceeds SQLite range", error,)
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
                crate::rows::classified_database_error(error, "replica event already exists")
            })?;
        }
        transaction.commit().await.map_err(database_error)
    }
}

async fn configure_connection(
    connection: &mut sqlx::pool::PoolConnection<sqlx::Sqlite>,
) -> Result<(), Error> {
    sqlx::query!("PRAGMA foreign_keys = ON")
        .execute(&mut **connection)
        .await
        .map_err(database_error)?;
    sqlx::query!("PRAGMA recursive_triggers = ON")
        .execute(&mut **connection)
        .await
        .map_err(database_error)?;
    Ok(())
}

impl ReplicaStore for SqliteReplicaStore {
    type Error = Error;

    fn load<'a>(
        &'a self,
        session_id: SessionId,
    ) -> BoxFuture<'a, Result<Vec<LogEvent>, Self::Error>> {
        Box::pin(self.load_events(session_id))
    }

    fn append<'a>(
        &'a self,
        session_id: SessionId,
        events: Vec<LogEvent>,
    ) -> BoxFuture<'a, Result<(), Self::Error>> {
        Box::pin(self.append_events(session_id, events))
    }
}
