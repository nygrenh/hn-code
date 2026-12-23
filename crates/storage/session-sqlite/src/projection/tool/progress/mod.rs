use crate::prelude::*;

use std::collections::BTreeSet;

use id_base::{ToolCallId, TurnId};
use session::{ActiveParentProgress, RunningToolProgress};

use crate::{
    columns::{blob, bytes_from, flag_from, int_from},
    error::corrupt,
};

const ENTITY: SessionEntity = SessionEntity::ToolCall;

pub(crate) async fn write(
    conn: &mut SqliteConnection,
    turn: TurnId,
    progress: &RunningToolProgress,
) -> StoreResult<()> {
    let turn = blob(&turn);
    let next = i64::from(progress.next_model_ordinal);
    let world = i64::from(progress.world_changing_started);
    let cutoff = i64::from(progress.permission_cutoff);
    let parent = progress.active_parent.as_ref();
    let parent_id = parent.map(|parent| blob(&parent.parent));
    let digest = parent
        .map(|parent| serde_base::encode(&parent.digest))
        .transpose()
        .stored(ENTITY, "digest")?;
    let open = parent.map(|parent| i64::from(parent.open_children));
    let aborted = parent.map(|parent| i64::from(parent.aborted));
    sqlx::query!("INSERT INTO running_tool_progress (turn_id, next_model_ordinal, world_changing_started, permission_cutoff, parent_id, digest, open_children, aborted)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
        ON CONFLICT(turn_id) DO UPDATE SET next_model_ordinal=excluded.next_model_ordinal, world_changing_started=excluded.world_changing_started, permission_cutoff=excluded.permission_cutoff, parent_id=excluded.parent_id, digest=excluded.digest, open_children=excluded.open_children, aborted=excluded.aborted",
        turn, next, world, cutoff, parent_id, digest, open, aborted)
        .execute(&mut *conn).await.sql(ENTITY)?;
    Ok(())
}

pub(crate) async fn read(
    conn: &mut SqliteConnection,
    turn: TurnId,
) -> StoreResult<RunningToolProgress> {
    let turn = blob(&turn);
    let row = sqlx::query!("SELECT next_model_ordinal, world_changing_started, permission_cutoff, parent_id, digest, open_children, aborted FROM running_tool_progress WHERE turn_id = ?1", turn)
        .fetch_optional(&mut *conn).await.sql(ENTITY)?;
    let row = row.ok_or_else(|| corrupt(ENTITY, "tool_progress"))?;
    let active_parent = match (row.parent_id, row.digest, row.open_children, row.aborted) {
        (None, None, None, None) => None,
        (Some(parent), Some(digest), Some(open_children), Some(aborted)) => {
            Some(ActiveParentProgress {
                parent: bytes_from(&parent, ENTITY, "parent_id")?,
                digest: serde_base::decode_strict(&digest).stored(ENTITY, "digest")?,
                open_children: int_from(open_children, ENTITY, "open_children")?,
                aborted: flag_from(aborted, ENTITY, "aborted")?,
            })
        }
        _ => return Err(corrupt(ENTITY, "progress")),
    };
    Ok(RunningToolProgress {
        next_model_ordinal: int_from(row.next_model_ordinal, ENTITY, "next_model_ordinal")?,
        world_changing_started: flag_from(
            row.world_changing_started,
            ENTITY,
            "world_changing_started",
        )?,
        permission_cutoff: flag_from(row.permission_cutoff, ENTITY, "permission_cutoff")?,
        active_parent,
    })
}

pub(crate) async fn seen_all(conn: &mut SqliteConnection) -> StoreResult<BTreeSet<ToolCallId>> {
    let ids = sqlx::query_scalar!("SELECT tool_call_id FROM tool_calls")
        .fetch_all(&mut *conn)
        .await
        .sql(ENTITY)?;
    ids.iter()
        .map(|id| bytes_from(id, ENTITY, "tool_call_id"))
        .collect()
}
