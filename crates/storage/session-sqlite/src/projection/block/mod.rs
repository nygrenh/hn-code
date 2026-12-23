//! `blocks`.
use crate::prelude::*;

use event_records::{Content, EventSeq};
use id_base::{BlockId, TurnId};
use session::{BlockRecord, BlockState};

use crate::columns::{
    ContentColumns, JoinedBlob, blob, block_kind_from, block_kind_text, bytes_from, content_from,
    flag_from, int_from, optional_seq, optional_seq_from, seq, seq_from, text_from,
};

use super::one_row;

const ENTITY: SessionEntity = SessionEntity::Block;

struct BlockRow {
    block_id: Vec<u8>,
    turn_id: Vec<u8>,
    round: i64,
    ordinal: i64,
    kind: String,
    state: String,
    partial: i64,
    content_inline: Option<String>,
    content_blob: Option<Vec<u8>>,
    content_preview: Option<String>,
    started_seq: i64,
    ended_seq: Option<i64>,
    blob_size: Option<i64>,
    blob_media_type: Option<String>,
}

impl TryFrom<BlockRow> for BlockRecord {
    type Error = session::Error;

    fn try_from(row: BlockRow) -> StoreResult<Self> {
        let joined = JoinedBlob {
            digest: row.content_blob,
            size: row.blob_size,
            media_type: row.blob_media_type,
        };
        Ok(Self {
            block_id: bytes_from(&row.block_id, ENTITY, "block_id")?,
            turn_id: bytes_from(&row.turn_id, ENTITY, "turn_id")?,
            round: int_from(row.round, ENTITY, "round")?,
            ordinal: int_from(row.ordinal, ENTITY, "ordinal")?,
            kind: block_kind_from(&row.kind)?,
            state: text_from(&row.state, ENTITY, "state")?,
            partial: flag_from(row.partial, ENTITY, "partial")?,
            content: content_from(row.content_inline, joined, row.content_preview, ENTITY)?,
            started_seq: seq_from(row.started_seq, ENTITY, "started_seq")?,
            ended_seq: optional_seq_from(row.ended_seq, ENTITY, "ended_seq")?,
        })
    }
}

pub(super) async fn insert(conn: &mut SqliteConnection, block: &BlockRecord) -> StoreResult<()> {
    let id = blob(&block.block_id);
    let turn = blob(&block.turn_id);
    let round = i64::from(block.round);
    let ordinal = i64::from(block.ordinal);
    let kind = block_kind_text(block.kind)?;
    let state = block.state.as_str();
    let partial = i64::from(block.partial);
    let content = ContentColumns::try_from(block.content.as_ref())?;
    let started = seq(block.started_seq)?;
    let ended = optional_seq(block.ended_seq)?;
    sqlx::query!(
        "INSERT INTO blocks
           (block_id, turn_id, round, ordinal, kind, state, partial, content_inline, content_blob,
            content_preview, content_len, started_seq, ended_seq, content_media_type)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        id,
        turn,
        round,
        ordinal,
        kind,
        state,
        partial,
        content.inline,
        content.blob,
        content.preview,
        content.len,
        started,
        ended,
        content.media_type,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

pub(super) async fn end(
    conn: &mut SqliteConnection,
    block: BlockId,
    state: BlockState,
    partial: bool,
    content: Option<&Content>,
    ended: EventSeq,
) -> StoreResult<()> {
    let id = blob(&block);
    let state = state.as_str();
    let partial = i64::from(partial);
    let content = ContentColumns::try_from(content)?;
    let ended = seq(ended)?;
    let changed = sqlx::query!(
        "UPDATE blocks SET state = ?1, partial = ?2, content_inline = ?3, content_blob = ?4,
           content_preview = ?5, content_len = ?6, ended_seq = ?7, content_media_type = ?8
         WHERE block_id = ?9 AND state = 'open'",
        state,
        partial,
        content.inline,
        content.blob,
        content.preview,
        content.len,
        ended,
        content.media_type,
        id,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    one_row(changed, ENTITY, "block is not open")
}

/// Reads a turn's blocks by ordinal.
pub(crate) async fn read_blocks(
    conn: &mut SqliteConnection,
    turn: TurnId,
) -> StoreResult<Vec<BlockRecord>> {
    let id = blob(&turn);
    let rows = sqlx::query_as!(
        BlockRow,
        r#"SELECT k.block_id, k.turn_id, k.round, k.ordinal, k.kind, k.state, k.partial,
                  k.content_inline, k.content_blob, k.content_preview, k.started_seq, k.ended_seq,
                  b.size AS "blob_size?", k.content_media_type AS "blob_media_type?"
           FROM blocks k LEFT JOIN blobs b ON b.digest = k.content_blob
           WHERE k.turn_id = ?1 ORDER BY k.ordinal"#,
        id,
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    rows.into_iter().map(BlockRecord::try_from).collect()
}
