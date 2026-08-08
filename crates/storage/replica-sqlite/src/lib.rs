#![forbid(unsafe_code)]

use base::BoxFuture;
use event_log::{EventHash, EventPayload, LogEvent};
use id_base::Id;
use replica::ReplicaStore;
use storage_base::{SqlitePool, prelude::Row, sqlx};
use time_base::Timestamp;

error_base::define_error!(
    Error,
    ErrorKind {
        Database,
        InvalidData,
        Conflict
    }
);

const CREATE_EVENTS: &str = "CREATE TABLE IF NOT EXISTS replica_events (
    session_id BLOB NOT NULL,
    sequence INTEGER NOT NULL,
    event_id BLOB NOT NULL,
    occurred_seconds INTEGER NOT NULL,
    occurred_nanos INTEGER NOT NULL,
    previous_hash BLOB,
    event_hash BLOB NOT NULL,
    kind TEXT NOT NULL,
    body TEXT NOT NULL,
    PRIMARY KEY (session_id, sequence),
    UNIQUE (session_id, event_id)
)";

#[derive(Clone)]
pub struct SqliteReplicaStore {
    pool: SqlitePool,
}

impl SqliteReplicaStore {
    pub async fn connect(database_url: &str) -> Result<Self, Error> {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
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
        sqlx::query(CREATE_EVENTS)
            .execute(&self.pool)
            .await
            .map_err(database_error)?;
        Ok(())
    }

    pub async fn load_events(&self, session_id: Id) -> Result<Vec<LogEvent>, Error> {
        let rows = sqlx::query(
            "SELECT sequence, event_id, occurred_seconds, occurred_nanos,
                    previous_hash, event_hash, kind, body
             FROM replica_events WHERE session_id = ? ORDER BY sequence ASC",
        )
        .bind(session_id.as_bytes().as_slice())
        .fetch_all(&self.pool)
        .await
        .map_err(database_error)?;

        rows.into_iter()
            .map(|row| row_to_event(session_id, &row))
            .collect()
    }

    pub async fn append_events(&self, session_id: Id, events: Vec<LogEvent>) -> Result<(), Error> {
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        for event in events {
            if event.session_id() != session_id {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    "event belongs to another session",
                ));
            }
            sqlx::query(
                "INSERT INTO replica_events
                 (session_id, sequence, event_id, occurred_seconds, occurred_nanos,
                  previous_hash, event_hash, kind, body)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(session_id.as_bytes().as_slice())
            .bind(i64::try_from(event.sequence()).map_err(|_| {
                Error::new(
                    ErrorKind::InvalidData,
                    "event sequence exceeds SQLite range",
                )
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
                Error::new_with_source(
                    ErrorKind::Conflict,
                    "replica event already exists",
                    Some(Box::new(error)),
                )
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
        .map_err(|_| Error::new(ErrorKind::InvalidData, "event sequence is negative"))?;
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
    Id::from_slice(bytes).map_err(|error| {
        Error::new_with_source(
            ErrorKind::InvalidData,
            "identifier is not a UUID",
            Some(Box::new(error)),
        )
    })
}

fn timestamp_from_columns(seconds: i64, nanos: i64) -> Result<Timestamp, Error> {
    let nanos = u32::try_from(nanos)
        .map_err(|_| Error::new(ErrorKind::InvalidData, "timestamp nanoseconds are invalid"))?;
    Timestamp::from_unix_timestamp(seconds)
        .and_then(|timestamp| timestamp.replace_nanosecond(nanos))
        .map_err(|error| {
            Error::new_with_source(
                ErrorKind::InvalidData,
                "timestamp is invalid",
                Some(Box::new(error)),
            )
        })
}

fn database_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    Error::new_with_source(
        ErrorKind::Database,
        "SQLite operation failed",
        Some(Box::new(error)),
    )
}

fn event_log_error(error: event_log::Error) -> Error {
    Error::new_with_source(
        ErrorKind::InvalidData,
        "event log data is invalid",
        Some(error.into_source()),
    )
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
}
