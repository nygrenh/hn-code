use crate::migration::migrator;
use crate::rows::{id_from_bytes, timestamp_from_columns};
use crate::{Error, ErrorKind};
use base::BoxFuture;
use event_log::{EventHash, EventLog, EventPayload, LogEvent};
use id_base::Id;
use session::{AppendResult, EventInput, IdempotencyKey, Session, SessionId, SessionRepository};
use storage_base::{SqlitePool, sqlx};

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
                    sqlx::query!("PRAGMA foreign_keys = ON")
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
        let session_id = session.id().as_bytes().to_vec();
        let project_id = session.project_id().as_bytes().to_vec();
        let created_at = session.created_at();
        let created_seconds = created_at.unix_timestamp();
        let created_nanos = i64::from(created_at.nanosecond());
        let status = session.status().as_str().to_owned();
        sqlx::query!(
            "INSERT INTO session_metadata
             (singleton, session_id, project_id, created_seconds, created_nanos, status)
             VALUES (1, ?, ?, ?, ?, ?)",
            session_id,
            project_id,
            created_seconds,
            created_nanos,
            status,
        )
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
        let status = session.status().as_str().to_owned();
        sqlx::query!(
            "UPDATE session_metadata SET status = ? WHERE singleton = 1",
            status
        )
        .execute(&mut *transaction)
        .await
        .map_err(database_error)?;
        transaction.commit().await.map_err(database_error)?;
        Ok(session)
    }

    pub async fn append_idempotent_event(
        &self,
        session_id: SessionId,
        key: IdempotencyKey,
        input: EventInput,
    ) -> Result<AppendResult, Error> {
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        let mut session = load_session_from(&mut transaction, session_id)
            .await?
            .ok_or_else(|| session_sqlite_err!(NotFound, "session does not exist"))?;

        if let Some(record) = load_idempotency(&mut transaction, session_id, key.request_id).await?
        {
            if record.command_identity != key.command_identity {
                return Err(session_sqlite_err!(
                    Conflict,
                    "request ID was already used for a different command",
                ));
            }
            let event =
                session
                    .events()
                    .iter()
                    .find(|event| event.sequence() == record.event_sequence)
                    .cloned()
                    .ok_or_else(|| {
                        session_sqlite_err!(
                            InvalidData,
                            "idempotency record refers to a missing event",
                        )
                    })?;
            transaction.rollback().await.map_err(database_error)?;
            return Ok(AppendResult {
                session,
                event,
                replayed: true,
            });
        }

        let event = session.append(input).map_err(session_error)?;
        insert_event(&mut transaction, &event).await?;
        let status = session.status().as_str().to_owned();
        sqlx::query!(
            "UPDATE session_metadata SET status = ? WHERE singleton = 1",
            status
        )
        .execute(&mut *transaction)
        .await
        .map_err(database_error)?;
        insert_idempotency(&mut transaction, session_id, key, event.sequence()).await?;
        transaction.commit().await.map_err(database_error)?;
        Ok(AppendResult {
            session,
            event,
            replayed: false,
        })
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

    fn append_idempotent<'a>(
        &'a self,
        session_id: SessionId,
        key: IdempotencyKey,
        input: EventInput,
    ) -> BoxFuture<'a, Result<AppendResult, Self::Error>> {
        Box::pin(self.append_idempotent_event(session_id, key, input))
    }
}

pub(crate) fn database_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    session_sqlite_err!(Database, "SQLite operation failed", error,)
}

pub(crate) fn session_error(error: session::Error) -> Error {
    session_sqlite_err!(InvalidData, "session event data is invalid", error,)
}

pub(crate) fn event_log_error(error: event_log::Error) -> Error {
    session_sqlite_err!(InvalidData, "event log data is invalid", error,)
}
async fn load_session_from(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: SessionId,
) -> Result<Option<Session>, Error> {
    let Some(row) = sqlx::query!(
        "SELECT session_id, project_id, created_seconds, created_nanos, status
         FROM session_metadata WHERE singleton = 1"
    )
    .fetch_optional(&mut **transaction)
    .await
    .map_err(database_error)?
    else {
        return Ok(None);
    };

    let stored_session_id = id_from_bytes(&row.session_id)?;
    if stored_session_id != session_id {
        return Err(session_sqlite_err!(
            Conflict,
            "requested session does not belong to this database",
        ));
    }
    let project_id = id_from_bytes(&row.project_id)?;
    let created_at = timestamp_from_columns(row.created_seconds, row.created_nanos)?;
    let stored_status = row.status;

    let rows = sqlx::query!(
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
            .sequence
            .try_into()
            .map_err(|_| session_sqlite_err!(InvalidData, "event sequence is negative"))?;
        let event_id = id_from_bytes(&row.event_id)?;
        let occurred_at = timestamp_from_columns(row.occurred_seconds, row.occurred_nanos)?;
        let previous_hash = row
            .previous_hash
            .map(|bytes| EventHash::from_bytes(&bytes))
            .transpose()
            .map_err(event_log_error)?;
        let hash = EventHash::from_bytes(&row.event_hash).map_err(event_log_error)?;
        let payload = EventPayload::from_storage(&row.kind, row.body).map_err(event_log_error)?;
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
    let sequence = i64::try_from(event.sequence()).map_err(|_| {
        session_sqlite_err!(InvalidData, "event sequence exceeds SQLite integer range",)
    })?;
    let event_id = event.event_id().as_bytes().to_vec();
    let occurred_seconds = event.occurred_at().unix_timestamp();
    let occurred_nanos = i64::from(event.occurred_at().nanosecond());
    let previous_hash = event.previous_hash().map(|hash| hash.as_bytes().to_vec());
    let event_hash = event.hash().as_bytes().to_vec();
    let kind = event.payload().kind().to_owned();
    let body = event.payload().body().to_owned();
    sqlx::query!(
        "INSERT INTO session_events
         (session_ref, sequence, event_id, occurred_seconds, occurred_nanos,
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
    .execute(&mut **transaction)
    .await
    .map_err(database_error)?;
    Ok(())
}

struct IdempotencyRecord {
    command_identity: [u8; 32],
    event_sequence: u64,
}

async fn load_idempotency(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: SessionId,
    request_id: Id,
) -> Result<Option<IdempotencyRecord>, Error> {
    let session_id = session_id.as_bytes().to_vec();
    let request_id = request_id.as_bytes().to_vec();
    let Some(row) = sqlx::query!(
        "SELECT command_identity, outcome, event_sequence
         FROM session_idempotency WHERE session_id = ? AND request_id = ?",
        session_id,
        request_id,
    )
    .fetch_optional(&mut **transaction)
    .await
    .map_err(database_error)?
    else {
        return Ok(None);
    };
    let outcome = row.outcome;
    if outcome != "event" {
        return Err(session_sqlite_err!(
            InvalidData,
            "idempotency record has an unknown outcome",
        ));
    }
    let identity = row.command_identity;
    let command_identity: [u8; 32] = identity
        .try_into()
        .map_err(|_| session_sqlite_err!(InvalidData, "command identity must contain 32 bytes"))?;
    let event_sequence = row
        .event_sequence
        .try_into()
        .map_err(|_| session_sqlite_err!(InvalidData, "idempotency event sequence is negative"))?;
    Ok(Some(IdempotencyRecord {
        command_identity,
        event_sequence,
    }))
}

async fn insert_idempotency(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: SessionId,
    key: IdempotencyKey,
    event_sequence: u64,
) -> Result<(), Error> {
    let session_id = session_id.as_bytes().to_vec();
    let request_id = key.request_id.as_bytes().to_vec();
    let command_identity = key.command_identity.to_vec();
    let event_sequence = i64::try_from(event_sequence).map_err(|_| {
        session_sqlite_err!(
            InvalidData,
            "idempotency event sequence exceeds SQLite range"
        )
    })?;
    sqlx::query!(
        "INSERT INTO session_idempotency
         (session_id, request_id, command_identity, outcome, event_sequence)
         VALUES (?, ?, ?, 'event', ?)",
        session_id,
        request_id,
        command_identity,
        event_sequence,
    )
    .execute(&mut **transaction)
    .await
    .map_err(|error| {
        session_sqlite_err!(
            Conflict,
            "could not persist the command idempotency record",
            error,
        )
    })?;
    Ok(())
}
