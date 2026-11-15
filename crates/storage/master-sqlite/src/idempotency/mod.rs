//! `master_idempotency` records.
//!
//! Invite plaintext codes never reach this table: the adapter stores the outcome bytes
//! its caller encodes, and the caller's outcome must not carry a code (E-P2-3).
use crate::prelude::*;

use catalog::{
    ActorKey, CommandDigest, CommandKind, IdempotencyClaim, IdempotencyCompletion,
    IdempotencyOutcome, IdempotencyRecord, IdempotencyRef, IdempotencyState, IdempotentWrite,
    PageLimit, PendingIdempotency, PendingResolution,
};
use id_base::{IdempotencyKey, SessionId};

use crate::{
    columns::{bytes_from, optional_time_from, time_from},
    error::{corrupt, idempotency_conflict, not_found},
    page::list_count,
};

const ENTITY: CatalogEntity = CatalogEntity::Idempotency;

struct IdempotencyRow {
    actor_key: Vec<u8>,
    command_digest: Vec<u8>,
    command_kind: String,
    completed_at: Option<i64>,
    created_at: i64,
    idempotency_key: Vec<u8>,
    pending_session_id: Option<Vec<u8>>,
    result: Option<Vec<u8>>,
    state: String,
}

impl IdempotencyRow {
    fn claim(&self) -> StoreResult<IdempotencyClaim> {
        Ok(IdempotencyClaim {
            reference: IdempotencyRef {
                actor_key: ActorKey::from_bytes(bytes_from(
                    self.actor_key.clone(),
                    ENTITY,
                    "actor_key",
                )?),
                key: IdempotencyKey::from_bytes(bytes_from(
                    self.idempotency_key.clone(),
                    ENTITY,
                    "idempotency_key",
                )?),
            },
            command_kind: CommandKind::try_from(self.command_kind.as_str())
                .stored(ENTITY, "command_kind")?,
            digest: CommandDigest::from_bytes(bytes_from(
                self.command_digest.clone(),
                ENTITY,
                "command_digest",
            )?),
            created_at: time_from(self.created_at, ENTITY, "created_at")?,
        })
    }
}

impl TryFrom<IdempotencyRow> for IdempotencyRecord {
    type Error = catalog::Error;

    fn try_from(row: IdempotencyRow) -> StoreResult<Self> {
        let claim = row.claim()?;
        let completed_at = optional_time_from(row.completed_at, ENTITY, "completed_at")?;
        let state = match (row.state.as_str(), row.result, completed_at) {
            ("pending", None, _) => IdempotencyState::Pending,
            ("done", Some(result), Some(completed_at)) => IdempotencyState::Done {
                outcome: IdempotencyOutcome::try_from(result).stored(ENTITY, "result")?,
                completed_at,
            },
            _ => return Err(corrupt(ENTITY, "state")),
        };
        Ok(Self { claim, state })
    }
}

impl TryFrom<IdempotencyRow> for PendingIdempotency {
    type Error = catalog::Error;

    fn try_from(row: IdempotencyRow) -> StoreResult<Self> {
        let claim = row.claim()?;
        let session = row
            .pending_session_id
            .ok_or_else(|| corrupt(ENTITY, "pending_session_id"))?;
        Ok(Self {
            claim,
            session_id: SessionId::from_bytes(bytes_from(session, ENTITY, "pending_session_id")?),
        })
    }
}

impl SqliteMasterStore {
    pub(crate) async fn idempotency_lookup(
        &self,
        reference: IdempotencyRef,
    ) -> StoreResult<Option<IdempotencyRecord>> {
        let mut tx = self.begin_read().await?;
        let actor_key_arg = reference.actor_key.as_bytes().as_slice();
        let key_arg = reference.key.as_bytes().as_slice();
        sqlx::query_as!(
            IdempotencyRow,
            "SELECT actor_key, command_digest, command_kind, completed_at, created_at,
                idempotency_key, pending_session_id, result, state
             FROM master_idempotency WHERE actor_key = ?1 AND idempotency_key = ?2",
            actor_key_arg,
            key_arg,
        )
        .fetch_optional(&mut *tx)
        .await
        .sql(ENTITY)?
        .map(IdempotencyRecord::try_from)
        .transpose()
    }

    pub(crate) async fn list_pending_idempotency(
        &self,
        limit: PageLimit,
    ) -> StoreResult<Vec<PendingIdempotency>> {
        let mut tx = self.begin_read().await?;
        let count = list_count(limit);
        sqlx::query_as!(
            IdempotencyRow,
            "SELECT actor_key, command_digest, command_kind, completed_at, created_at,
                idempotency_key, pending_session_id, result, state
             FROM master_idempotency WHERE state = 'pending' AND pending_session_id IS NOT NULL
             ORDER BY created_at, actor_key, idempotency_key LIMIT ?1",
            count,
        )
        .fetch_all(&mut *tx)
        .await
        .sql(ENTITY)?
        .into_iter()
        .map(PendingIdempotency::try_from)
        .collect()
    }

    pub(crate) async fn prune_idempotency(&self, created_before: Timestamp) -> StoreResult<u64> {
        let mut tx = self.begin_write().await?;
        let before = created_before.unix_millis();
        let deleted = sqlx::query!(
            "DELETE FROM master_idempotency WHERE state = 'done' AND created_at < ?1",
            before,
        )
        .execute(&mut *tx)
        .await
        .sql(ENTITY)?;
        tx.commit().await.sql(ENTITY)?;
        Ok(deleted.rows_affected())
    }

    pub(crate) async fn resolve_pending_idempotency(
        &self,
        reference: IdempotencyRef,
        resolution: PendingResolution,
    ) -> StoreResult<()> {
        let mut tx = self.begin_write().await?;
        let actor_key = reference.actor_key.as_bytes().as_slice();
        let key = reference.key.as_bytes().as_slice();
        let affected = match resolution {
            PendingResolution::Done {
                outcome,
                completed_at,
            } => {
                let completed_at = completed_at.unix_millis();
                let outcome_arg = outcome.as_bytes();
                sqlx::query!(
                    "UPDATE master_idempotency
                     SET state = 'done', result = ?3, completed_at = ?4, pending_session_id = NULL
                     WHERE actor_key = ?1 AND idempotency_key = ?2 AND state = 'pending'",
                    actor_key,
                    key,
                    outcome_arg,
                    completed_at,
                )
                .execute(&mut *tx)
                .await
            }
            PendingResolution::Discard => {
                sqlx::query!(
                    "DELETE FROM master_idempotency
                     WHERE actor_key = ?1 AND idempotency_key = ?2 AND state = 'pending'",
                    actor_key,
                    key,
                )
                .execute(&mut *tx)
                .await
            }
        }
        .sql(ENTITY)?;
        if affected.rows_affected() == 0 {
            return Err(not_found(ENTITY));
        }
        tx.commit().await.sql(ENTITY)
    }
}

/// Finishes the other `pending` records of a session with the same outcome, since
/// repeated delete requests share one deletion.
pub(crate) async fn complete_linked(
    conn: &mut SqliteConnection,
    outcome: &IdempotencyOutcome,
    completed_at: Timestamp,
    session_id: SessionId,
) -> StoreResult<()> {
    let completed_at = completed_at.unix_millis();
    let session_id_arg = session_id.as_bytes().as_slice();
    let outcome_arg = outcome.as_bytes();
    sqlx::query!(
        "UPDATE master_idempotency
         SET state = 'done', result = ?2, completed_at = ?3, pending_session_id = NULL
         WHERE state = 'pending' AND pending_session_id = ?1",
        session_id_arg,
        outcome_arg,
        completed_at,
    )
    .execute(conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

/// Finishes a `pending` record linked to `session_id`.
pub(crate) async fn complete_pending(
    conn: &mut SqliteConnection,
    completion: &IdempotencyCompletion,
    session_id: SessionId,
) -> StoreResult<()> {
    let completed_at = completion.completed_at.unix_millis();
    let actor_key_arg = completion.reference.actor_key.as_bytes().as_slice();
    let key_arg = completion.reference.key.as_bytes().as_slice();
    let session_id_arg = session_id.as_bytes().as_slice();
    let outcome_arg = completion.outcome.as_bytes();
    let updated = sqlx::query!(
        "UPDATE master_idempotency
         SET state = 'done', result = ?4, completed_at = ?5, pending_session_id = NULL
         WHERE actor_key = ?1 AND idempotency_key = ?2 AND state = 'pending'
            AND pending_session_id = ?3",
        actor_key_arg,
        key_arg,
        session_id_arg,
        outcome_arg,
        completed_at,
    )
    .execute(conn)
    .await
    .sql(ENTITY)?;
    if updated.rows_affected() == 0 {
        return Err(not_found(ENTITY));
    }
    Ok(())
}

/// Removes every `pending` record linked to `session_id`.
pub(crate) async fn discard_linked(
    conn: &mut SqliteConnection,
    session_id: SessionId,
) -> StoreResult<()> {
    let session_id_arg = session_id.as_bytes().as_slice();
    sqlx::query!(
        "DELETE FROM master_idempotency WHERE state = 'pending' AND pending_session_id = ?1",
        session_id_arg,
    )
    .execute(conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

/// Inserts the `pending` record of a multi-step command, linked to its session.
pub(crate) async fn record_pending(
    conn: &mut SqliteConnection,
    claim: &IdempotencyClaim,
    session_id: SessionId,
) -> StoreResult<()> {
    let created_at = claim.created_at.unix_millis();
    let actor_key_arg = claim.reference.actor_key.as_bytes().as_slice();
    let key_arg = claim.reference.key.as_bytes().as_slice();
    let command_kind_arg = claim.command_kind.as_str();
    let digest_arg = claim.digest.as_bytes().as_slice();
    let session_id_arg = session_id.as_bytes().as_slice();
    let inserted = sqlx::query!(
        "INSERT INTO master_idempotency (actor_key, idempotency_key, command_kind, command_digest,
            state, pending_session_id, created_at)
         VALUES (?1, ?2, ?3, ?4, 'pending', ?5, ?6)
         ON CONFLICT (actor_key, idempotency_key) DO NOTHING",
        actor_key_arg,
        key_arg,
        command_kind_arg,
        digest_arg,
        session_id_arg,
        created_at,
    )
    .execute(conn)
    .await
    .sql(ENTITY)?;
    if inserted.rows_affected() == 0 {
        return Err(idempotency_conflict());
    }
    Ok(())
}

/// Records a finished single-transaction command; an existing key is a conflict.
pub(crate) async fn record_write(
    conn: &mut SqliteConnection,
    write: &IdempotentWrite,
) -> StoreResult<()> {
    let claim = &write.claim;
    let created_at = claim.created_at.unix_millis();
    let actor_key_arg = claim.reference.actor_key.as_bytes().as_slice();
    let key_arg = claim.reference.key.as_bytes().as_slice();
    let command_kind_arg = claim.command_kind.as_str();
    let digest_arg = claim.digest.as_bytes().as_slice();
    let outcome_arg = write.outcome.as_bytes();
    let inserted = sqlx::query!(
        "INSERT INTO master_idempotency (actor_key, idempotency_key, command_kind, command_digest,
            state, result, created_at, completed_at)
         VALUES (?1, ?2, ?3, ?4, 'done', ?5, ?6, ?6)
         ON CONFLICT (actor_key, idempotency_key) DO NOTHING",
        actor_key_arg,
        key_arg,
        command_kind_arg,
        digest_arg,
        outcome_arg,
        created_at,
    )
    .execute(conn)
    .await
    .sql(ENTITY)?;
    if inserted.rows_affected() == 0 {
        return Err(idempotency_conflict());
    }
    Ok(())
}
