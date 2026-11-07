//! The session-scoped `idempotency` table.
use crate::prelude::*;

use session::{
    ActorKey, CommandKindText, IDEMPOTENCY_RETENTION, IdempotencyOutcome, IdempotencyRecord,
    IdempotencyRef,
};
use work_queue::{CommandDigest, CommandKind};

use crate::{
    SqliteSessionDb,
    columns::{blob, bytes_from, optional_blob, optional_bytes_from, text_from, time_from},
    error::{conflict, corrupt, idempotency_conflict},
};

const ENTITY: SessionEntity = SessionEntity::Idempotency;

struct IdempotencyRow {
    actor_key: Vec<u8>,
    idempotency_key: Vec<u8>,
    command_kind: String,
    command_digest: Vec<u8>,
    item_id: Option<Vec<u8>>,
    result: Vec<u8>,
    created_at: i64,
}

impl TryFrom<IdempotencyRow> for IdempotencyRecord {
    type Error = session::Error;

    fn try_from(row: IdempotencyRow) -> StoreResult<Self> {
        let actor_key: [u8; 32] = row
            .actor_key
            .try_into()
            .map_err(|_length| corrupt(ENTITY, "actor_key"))?;
        let digest: [u8; 32] = row
            .command_digest
            .try_into()
            .map_err(|_length| corrupt(ENTITY, "command_digest"))?;
        let command_kind = if row.command_kind == CommandKindText::RespondApproval.as_str() {
            CommandKindText::RespondApproval
        } else {
            CommandKindText::Queue(text_from::<CommandKind>(
                &row.command_kind,
                ENTITY,
                "command_kind",
            )?)
        };
        Ok(Self {
            reference: IdempotencyRef {
                actor_key: ActorKey::from_bytes(actor_key),
                key: bytes_from(&row.idempotency_key, ENTITY, "idempotency_key")?,
            },
            command_kind,
            digest: CommandDigest::from_bytes(digest),
            item_id: optional_bytes_from(row.item_id.as_deref(), ENTITY, "item_id")?,
            outcome: IdempotencyOutcome::new(row.result).stored(ENTITY, "result")?,
            created_at: time_from(row.created_at, ENTITY, "created_at")?,
        })
    }
}

async fn select_record(
    conn: &mut SqliteConnection,
    reference: &IdempotencyRef,
) -> StoreResult<Option<IdempotencyRecord>> {
    let actor_key = reference.actor_key.as_bytes().to_vec();
    let key = blob(&reference.key);
    let row = sqlx::query_as!(
        IdempotencyRow,
        "SELECT actor_key, idempotency_key, command_kind, command_digest, item_id, result, created_at
         FROM idempotency WHERE actor_key = ?1 AND idempotency_key = ?2",
        actor_key,
        key,
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?;
    row.map(IdempotencyRecord::try_from).transpose()
}

/// Rejects a key that already ran, before anything else is written.
pub(crate) async fn check_unused(
    conn: &mut SqliteConnection,
    record: &IdempotencyRecord,
) -> StoreResult<()> {
    match select_record(conn, &record.reference).await? {
        None => Ok(()),
        Some(stored) if stored.digest == record.digest => Err(conflict(
            ENTITY,
            "idempotency_key",
            session::ConflictCurrent::Unspecified,
            "this command already ran; its stored outcome is the answer",
        )),
        Some(_) => Err(idempotency_conflict()),
    }
}

/// Inserts the command's row and prunes beyond the retention.
pub(crate) async fn insert_record(
    conn: &mut SqliteConnection,
    record: &IdempotencyRecord,
) -> StoreResult<()> {
    let actor_key = record.reference.actor_key.as_bytes().to_vec();
    let key = blob(&record.reference.key);
    let kind = record.command_kind.as_str();
    let digest = record.digest.as_bytes().to_vec();
    let item = optional_blob(record.item_id.as_ref());
    let outcome = record.outcome.as_bytes();
    let created_at = record.created_at.unix_millis();
    sqlx::query!(
        "INSERT INTO idempotency
           (actor_key, idempotency_key, command_kind, command_digest, item_id, result, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        actor_key,
        key,
        kind,
        digest,
        item,
        outcome,
        created_at,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    let retention = i64::from(IDEMPOTENCY_RETENTION);
    sqlx::query!(
        "DELETE FROM idempotency WHERE (actor_key, idempotency_key) IN (
           SELECT actor_key, idempotency_key FROM idempotency
           ORDER BY created_at DESC, actor_key DESC, idempotency_key DESC
           LIMIT -1 OFFSET ?1
         )",
        retention,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

impl SqliteSessionDb {
    pub(crate) async fn read_idempotency(
        &self,
        reference: IdempotencyRef,
    ) -> StoreResult<Option<IdempotencyRecord>> {
        let mut tx = self.begin_read().await?;
        select_record(&mut tx, &reference).await
    }
}
