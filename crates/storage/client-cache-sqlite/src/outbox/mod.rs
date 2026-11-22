//! The `outbox` table: durable intents with an owner instance and heartbeat.
use crate::prelude::*;

use client_state::{
    MAX_OUTBOX_PAYLOAD_BYTES, OUTBOX_OWNER_STALE_AFTER, OwnerInstance, StoredIntent,
};
use id_base::{IdempotencyKey, MasterId, SessionId};

use crate::columns::{
    bounded, key_from, master_from, outbox_state_from, outbox_state_text, session_from, time_from,
    u32_from,
};
use crate::error::conflict;
use crate::registry::require_active;

struct OutboxRow {
    master_id: Vec<u8>,
    idempotency_key: Vec<u8>,
    session_id: Option<Vec<u8>>,
    order_key: i64,
    payload: Vec<u8>,
    state: String,
    attempts: i64,
    created_at: i64,
    owner_instance: Vec<u8>,
    owner_heartbeat_at: i64,
}

/// A row with its ownership columns, carried across a rebuild.
pub(crate) struct SalvagedIntent {
    intent: StoredIntent,
    order_key: i64,
    owner: OwnerInstance,
    heartbeat_at: Timestamp,
}

impl TryFrom<OutboxRow> for SalvagedIntent {
    type Error = Error;

    fn try_from(row: OutboxRow) -> Result<Self, Error> {
        bounded(row.payload.len(), MAX_OUTBOX_PAYLOAD_BYTES, "payload").stored("payload")?;
        let owner = <[u8; 16]>::try_from(row.owner_instance.as_slice()).stored("owner_instance")?;
        Ok(Self {
            intent: StoredIntent {
                master: master_from(&row.master_id)?,
                idempotency_key: key_from(&row.idempotency_key)?,
                session: row.session_id.as_deref().map(session_from).transpose()?,
                state: outbox_state_from(&row.state)?,
                attempts: u32_from(row.attempts, "attempts")?,
                created_at: time_from(row.created_at, "created_at")?,
                payload: row.payload,
            },
            order_key: row.order_key,
            owner: OwnerInstance::from_bytes(owner),
            heartbeat_at: time_from(row.owner_heartbeat_at, "owner_heartbeat_at")?,
        })
    }
}

/// Every row, for a rebuild.
pub(crate) async fn all(conn: &mut SqliteConnection) -> Result<Vec<SalvagedIntent>, Error> {
    let rows = sqlx::query_as!(
        OutboxRow,
        r#"SELECT master_id AS "master_id!", idempotency_key AS "idempotency_key!", session_id,
            order_key, payload, state, attempts, created_at, owner_instance, owner_heartbeat_at
           FROM outbox ORDER BY master_id, order_key"#
    )
    .fetch_all(&mut *conn)
    .await
    .sql()?;
    rows.into_iter().map(SalvagedIntent::try_from).collect()
}

/// Writes a salvaged row unchanged.
pub(crate) async fn insert_salvaged(
    conn: &mut SqliteConnection,
    salvaged: &SalvagedIntent,
) -> Result<(), Error> {
    let intent = &salvaged.intent;
    let columns = Columns::of(intent);
    let owner = salvaged.owner.as_bytes().to_vec();
    let heartbeat = salvaged.heartbeat_at.unix_millis();
    sqlx::query!(
        "INSERT INTO outbox (master_id, idempotency_key, session_id, order_key, payload, state,
            attempts, created_at, owner_instance, owner_heartbeat_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        columns.master_id,
        columns.key,
        columns.session_id,
        salvaged.order_key,
        intent.payload,
        columns.state,
        columns.attempts,
        columns.created_at,
        owner,
        heartbeat,
    )
    .execute(&mut *conn)
    .await
    .sql()?;
    Ok(())
}

/// Inserts a new entry for `owner`, or updates the one it holds.
pub(crate) async fn put(
    conn: &mut SqliteConnection,
    owner: OwnerInstance,
    intent: &StoredIntent,
    now: Timestamp,
) -> Result<(), Error> {
    bounded(intent.payload.len(), MAX_OUTBOX_PAYLOAD_BYTES, "payload")?;
    require_active(conn, intent.master).await?;
    let columns = Columns::of(intent);
    let owner_bytes = owner.as_bytes().to_vec();
    let now = now.unix_millis();
    match current_owner(conn, intent.master, intent.idempotency_key).await? {
        Some(current) if current != owner => {
            return Err(conflict("another runtime owns this outbox entry"));
        }
        Some(_) => {
            sqlx::query!(
                "UPDATE outbox SET payload = ?1, state = ?2, attempts = ?3,
                    owner_heartbeat_at = MAX(owner_heartbeat_at, ?4)
                 WHERE master_id = ?5 AND idempotency_key = ?6",
                intent.payload,
                columns.state,
                columns.attempts,
                now,
                columns.master_id,
                columns.key,
            )
            .execute(&mut *conn)
            .await
            .sql()?;
        }
        None => {
            sqlx::query!(
                "INSERT INTO outbox (master_id, idempotency_key, session_id, order_key, payload,
                    state, attempts, created_at, owner_instance, owner_heartbeat_at)
                 VALUES (?1, ?2, ?3,
                    (SELECT COALESCE(MAX(order_key), 0) + 1 FROM outbox WHERE master_id = ?1),
                    ?4, ?5, ?6, ?7, ?8, ?9)",
                columns.master_id,
                columns.key,
                columns.session_id,
                intent.payload,
                columns.state,
                columns.attempts,
                columns.created_at,
                owner_bytes,
                now,
            )
            .execute(&mut *conn)
            .await
            .sql()?;
        }
    }
    Ok(())
}

/// Deletes the entry when `owner` holds it.
pub(crate) async fn remove(
    conn: &mut SqliteConnection,
    owner: OwnerInstance,
    master: MasterId,
    key: IdempotencyKey,
) -> Result<(), Error> {
    match current_owner(conn, master, key).await? {
        None => Ok(()),
        Some(current) if current != owner => {
            Err(conflict("another runtime owns this outbox entry"))
        }
        Some(_) => {
            let master_id = master.into_bytes().to_vec();
            let key = key.into_bytes().to_vec();
            sqlx::query!(
                "DELETE FROM outbox WHERE master_id = ?1 AND idempotency_key = ?2",
                master_id,
                key
            )
            .execute(&mut *conn)
            .await
            .sql()?;
            Ok(())
        }
    }
}

/// Refreshes every heartbeat of `owner`; heartbeats never move backwards.
pub(crate) async fn heartbeat(
    conn: &mut SqliteConnection,
    owner: OwnerInstance,
    now: Timestamp,
) -> Result<(), Error> {
    let owner = owner.as_bytes().to_vec();
    let now = now.unix_millis();
    sqlx::query!(
        "UPDATE outbox SET owner_heartbeat_at = MAX(owner_heartbeat_at, ?1)
         WHERE owner_instance = ?2",
        now,
        owner
    )
    .execute(&mut *conn)
    .await
    .sql()?;
    Ok(())
}

/// Takes over stale entries of `master`, then returns all `owner` holds, in order.
pub(crate) async fn claim(
    conn: &mut SqliteConnection,
    owner: OwnerInstance,
    master: MasterId,
    now: Timestamp,
) -> Result<Vec<StoredIntent>, Error> {
    let master_id = master.into_bytes().to_vec();
    let owner = owner.as_bytes().to_vec();
    // Strictly older than the threshold is stale; before the epoch nothing is.
    let stale_before = now
        .checked_sub(OUTBOX_OWNER_STALE_AFTER)
        .map_or(0, Timestamp::unix_millis);
    let now = now.unix_millis();
    sqlx::query!(
        "UPDATE outbox SET owner_instance = ?1, owner_heartbeat_at = ?2
         WHERE master_id = ?3 AND owner_instance != ?1 AND owner_heartbeat_at < ?4",
        owner,
        now,
        master_id,
        stale_before,
    )
    .execute(&mut *conn)
    .await
    .sql()?;
    sqlx::query!(
        "UPDATE outbox SET owner_heartbeat_at = MAX(owner_heartbeat_at, ?1)
         WHERE master_id = ?2 AND owner_instance = ?3",
        now,
        master_id,
        owner,
    )
    .execute(&mut *conn)
    .await
    .sql()?;
    let rows = sqlx::query_as!(
        OutboxRow,
        r#"SELECT master_id AS "master_id!", idempotency_key AS "idempotency_key!", session_id,
            order_key, payload, state, attempts, created_at, owner_instance, owner_heartbeat_at
           FROM outbox WHERE master_id = ?1 AND owner_instance = ?2 ORDER BY order_key"#,
        master_id,
        owner,
    )
    .fetch_all(&mut *conn)
    .await
    .sql()?;
    rows.into_iter()
        .map(|row| SalvagedIntent::try_from(row).map(|salvaged| salvaged.intent))
        .collect()
}

/// Deletes the master's entries (revocation).
pub(crate) async fn purge(conn: &mut SqliteConnection, master: MasterId) -> Result<(), Error> {
    let master_id = master.into_bytes().to_vec();
    sqlx::query!("DELETE FROM outbox WHERE master_id = ?1", master_id)
        .execute(&mut *conn)
        .await
        .sql()?;
    Ok(())
}

async fn current_owner(
    conn: &mut SqliteConnection,
    master: MasterId,
    key: IdempotencyKey,
) -> Result<Option<OwnerInstance>, Error> {
    let master_id = master.into_bytes().to_vec();
    let key = key.into_bytes().to_vec();
    let owner = sqlx::query_scalar!(
        "SELECT owner_instance FROM outbox WHERE master_id = ?1 AND idempotency_key = ?2",
        master_id,
        key
    )
    .fetch_optional(&mut *conn)
    .await
    .sql()?;
    owner
        .map(|bytes| {
            <[u8; 16]>::try_from(bytes.as_slice())
                .stored("owner_instance")
                .map(OwnerInstance::from_bytes)
        })
        .transpose()
}

/// Bound column values of an intent.
struct Columns {
    master_id: Vec<u8>,
    key: Vec<u8>,
    session_id: Option<Vec<u8>>,
    state: &'static str,
    attempts: i64,
    created_at: i64,
}

impl Columns {
    fn of(intent: &StoredIntent) -> Self {
        Self {
            master_id: intent.master.into_bytes().to_vec(),
            key: intent.idempotency_key.into_bytes().to_vec(),
            session_id: intent
                .session
                .map(|session: SessionId| session.into_bytes().to_vec()),
            state: outbox_state_text(intent.state),
            attempts: i64::from(intent.attempts),
            created_at: intent.created_at.unix_millis(),
        }
    }
}
