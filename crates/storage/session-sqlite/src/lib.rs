#![forbid(unsafe_code)]

use base::BoxFuture;
use event_log::{EventHash, EventPayload, LogEvent};
use id_base::Id;
use session::{EventInput, Session, SessionId, SessionRepository};
use storage_base::{SqlitePool, prelude::Row, sqlx};
use time_base::Timestamp;

error_base::define_error!(
    Error,
    ErrorKind {
        Database,
        NotFound,
        InvalidData,
        Conflict
    }
);

const CREATE_SESSIONS: &str = "CREATE TABLE IF NOT EXISTS sessions (
    session_id BLOB PRIMARY KEY NOT NULL,
    project_id BLOB NOT NULL,
    created_seconds INTEGER NOT NULL,
    created_nanos INTEGER NOT NULL,
    status TEXT NOT NULL
)";

const CREATE_EVENTS: &str = "CREATE TABLE IF NOT EXISTS session_events (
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
    UNIQUE (event_id),
    FOREIGN KEY (session_id) REFERENCES sessions(session_id)
)";

#[derive(Clone)]
pub struct SqliteSessionRepository {
    pool: SqlitePool,
}

impl SqliteSessionRepository {
    pub async fn connect(database_url: &str) -> Result<Self, Error> {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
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
        sqlx::query(CREATE_SESSIONS)
            .execute(&self.pool)
            .await
            .map_err(database_error)?;
        sqlx::query(CREATE_EVENTS)
            .execute(&self.pool)
            .await
            .map_err(database_error)?;
        Ok(())
    }

    pub async fn create_session(&self, session: Session) -> Result<(), Error> {
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        sqlx::query(
            "INSERT INTO sessions
             (session_id, project_id, created_seconds, created_nanos, status)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(session.id().as_bytes().as_slice())
        .bind(session.project_id().as_bytes().as_slice())
        .bind(session.created_at().unix_timestamp())
        .bind(i64::from(session.created_at().nanosecond()))
        .bind(session.status().as_str())
        .execute(&mut *transaction)
        .await
        .map_err(|error| {
            Error::new_with_source(
                ErrorKind::Conflict,
                "session already exists or could not be created",
                Some(Box::new(error)),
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
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "session does not exist"))?;
        let event = session.append(input).map_err(session_error)?;
        insert_event(&mut transaction, &event).await?;
        sqlx::query("UPDATE sessions SET status = ? WHERE session_id = ?")
            .bind(session.status().as_str())
            .bind(session_id.as_bytes().as_slice())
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
        "SELECT project_id, created_seconds, created_nanos, status
         FROM sessions WHERE session_id = ?",
    )
    .bind(session_id.as_bytes().as_slice())
    .fetch_optional(&mut **transaction)
    .await
    .map_err(database_error)?
    else {
        return Ok(None);
    };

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
         FROM session_events WHERE session_id = ? ORDER BY sequence ASC",
    )
    .bind(session_id.as_bytes().as_slice())
    .fetch_all(&mut **transaction)
    .await
    .map_err(database_error)?;

    let mut events = Vec::with_capacity(rows.len());
    for row in rows {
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
        return Err(Error::new(
            ErrorKind::InvalidData,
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
         (session_id, sequence, event_id, occurred_seconds, occurred_nanos,
          previous_hash, event_hash, kind, body)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(event.session_id().as_bytes().as_slice())
    .bind(i64::try_from(event.sequence()).map_err(|_| {
        Error::new(
            ErrorKind::InvalidData,
            "event sequence exceeds SQLite integer range",
        )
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

fn session_error(error: session::Error) -> Error {
    Error::new_with_source(
        ErrorKind::InvalidData,
        "session event data is invalid",
        Some(error.into_source()),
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
    pub use crate::{Error, ErrorKind, SqliteSessionRepository};
}

pub mod re_exports {
    pub use storage_base::SqlitePool;
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::ProjectId;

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
}
