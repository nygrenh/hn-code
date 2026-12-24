//! `context_roots` and `context_root_messages`.
use crate::prelude::*;

use std::num::NonZeroU32;

use id_base::{ContextRootId, PlanId, TurnId};
use session::{
    Anchor, ContextRootRecord, KeptText, PlanText, RootHead, RootPlace, RootSeed, RootText,
    RootView,
};

use crate::{
    columns::{
        ContentColumns, JoinedBlob, blob, bytes_from, content_from, optional_blob,
        optional_bytes_from, optional_int_from, seq,
    },
    error::corrupt,
};

use super::message::select_message;

const ENTITY: SessionEntity = SessionEntity::ContextRoot;

struct HeadRow {
    root_id: Vec<u8>,
    previous_root_id: Option<Vec<u8>>,
    at_turn_id: Vec<u8>,
    before_round: Option<i64>,
    anchor_turn_id: Vec<u8>,
    anchor_round: Option<i64>,
}

impl TryFrom<HeadRow> for RootHead {
    type Error = session::Error;

    fn try_from(row: HeadRow) -> StoreResult<Self> {
        let at: TurnId = bytes_from(&row.at_turn_id, ENTITY, "at_turn_id")?;
        let anchor: TurnId = bytes_from(&row.anchor_turn_id, ENTITY, "anchor_turn_id")?;
        Ok(Self {
            id: bytes_from(&row.root_id, ENTITY, "root_id")?,
            previous: optional_bytes_from(
                row.previous_root_id.as_deref(),
                ENTITY,
                "previous_root_id",
            )?,
            place: match positive_from(row.before_round, "before_round")? {
                None => RootPlace::AfterTurn(at),
                Some(round) => RootPlace::BeforeRound { turn: at, round },
            },
            anchor: match positive_from(row.anchor_round, "anchor_round")? {
                None => Anchor::Turn(anchor),
                Some(round) => Anchor::Round {
                    turn: anchor,
                    round,
                },
            },
        })
    }
}

fn positive_from(value: Option<i64>, detail: &'static str) -> StoreResult<Option<NonZeroU32>> {
    optional_int_from::<u32>(value, ENTITY, detail)?
        .map(|value| NonZeroU32::new(value).ok_or_else(|| corrupt(ENTITY, detail)))
        .transpose()
}

pub(super) async fn insert(
    conn: &mut SqliteConnection,
    record: &ContextRootRecord,
) -> StoreResult<()> {
    let root = &record.root;
    let id = blob(&root.head.id);
    let previous = optional_blob(root.head.previous.as_ref());
    let at = blob(&root.head.place.turn());
    let before = root.head.place.before_round().map(|it| i64::from(it.get()));
    let anchor = blob(&root.head.anchor.turn());
    let anchor_round = root.head.anchor.round().map(|it| i64::from(it.get()));
    let (seed, summary, text) = match &root.seed {
        RootSeed::Summary { summary, text, .. } => ("summary", Some(blob(summary)), Some(text)),
        RootSeed::Plan(_) => ("plan", None, None),
    };
    let plan = optional_blob(root.seed.plan().as_ref());
    let content = ContentColumns::try_from(text)?;
    let created = seq(record.created_seq)?;
    let created_at = record.created_at.unix_millis();
    sqlx::query!(
        "INSERT INTO context_roots
           (root_id, previous_root_id, at_turn_id, before_round, anchor_turn_id, anchor_round, seed,
            summary_id, plan_id, content_inline, content_blob, content_media_type, content_preview,
            content_len, created_seq, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        id,
        previous,
        at,
        before,
        anchor,
        anchor_round,
        seed,
        summary,
        plan,
        content.inline,
        content.blob,
        content.media_type,
        content.preview,
        content.len,
        created,
        created_at,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    for (ordinal, kept) in root.kept.iter().enumerate() {
        let ordinal = i64::try_from(ordinal).map_err(|_range| corrupt(ENTITY, "ordinal"))?;
        let message = blob(&kept.message);
        let bytes = kept.kept_bytes.map(|bytes| i64::from(bytes.get()));
        sqlx::query!(
            "INSERT INTO context_root_messages (root_id, ordinal, message_id, kept_bytes)
             VALUES (?1, ?2, ?3, ?4)",
            id,
            ordinal,
            message,
            bytes,
        )
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    }
    Ok(())
}

/// Reads the pointers of every root, oldest first.
pub(crate) async fn read_root_heads(conn: &mut SqliteConnection) -> StoreResult<Vec<RootHead>> {
    let rows = sqlx::query_as!(
        HeadRow,
        "SELECT root_id, previous_root_id, at_turn_id, before_round, anchor_turn_id, anchor_round
         FROM context_roots ORDER BY created_seq"
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    rows.into_iter().map(RootHead::try_from).collect()
}

/// Reads a root as a request shows it: its text, its plan and the messages it keeps.
pub(crate) async fn read_root_view(
    conn: &mut SqliteConnection,
    root: ContextRootId,
) -> StoreResult<RootView> {
    let id = blob(&root);
    let row = sqlx::query!(
        r#"SELECT r.anchor_turn_id, r.anchor_round, r.seed, r.plan_id, r.content_inline,
                  r.content_blob, r.content_preview, r.content_media_type,
                  b.size AS "blob_size?"
           FROM context_roots r LEFT JOIN blobs b ON b.digest = r.content_blob
           WHERE r.root_id = ?1"#,
        id,
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?
    .ok_or_else(|| corrupt(ENTITY, "root_id"))?;
    let turn: TurnId = bytes_from(&row.anchor_turn_id, ENTITY, "anchor_turn_id")?;
    let anchor = match positive_from(row.anchor_round, "anchor_round")? {
        None => Anchor::Turn(turn),
        Some(round) => Anchor::Round { turn, round },
    };
    let plan = match optional_bytes_from(row.plan_id.as_deref(), ENTITY, "plan_id")? {
        None => None,
        Some(plan) => Some(read_plan(conn, plan).await?),
    };
    let joined = JoinedBlob {
        digest: row.content_blob,
        size: row.blob_size,
        media_type: row.content_media_type,
    };
    let content = content_from(row.content_inline, joined, row.content_preview, ENTITY)?;
    let text = match (row.seed.as_str(), content, plan) {
        ("summary", Some(text), carried_plan) => RootText::Summary { text, carried_plan },
        ("plan", None, Some(plan)) => RootText::Plan(plan),
        _ => return Err(corrupt(ENTITY, "seed")),
    };
    Ok(RootView {
        id: root,
        anchor,
        text,
        kept: read_kept(conn, &id).await?,
    })
}

async fn read_plan(conn: &mut SqliteConnection, plan: PlanId) -> StoreResult<PlanText> {
    let id = blob(&plan);
    let row = sqlx::query!("SELECT title, body FROM plans WHERE plan_id = ?1", id)
        .fetch_optional(&mut *conn)
        .await
        .sql(ENTITY)?
        .ok_or_else(|| corrupt(ENTITY, "plan_id"))?;
    Ok(PlanText {
        plan_id: plan,
        title: row.title,
        body: row.body,
    })
}

async fn read_kept(conn: &mut SqliteConnection, root: &[u8]) -> StoreResult<Vec<KeptText>> {
    let rows = sqlx::query!(
        "SELECT message_id, kept_bytes FROM context_root_messages
         WHERE root_id = ?1 ORDER BY ordinal",
        root,
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    let mut kept = Vec::with_capacity(rows.len());
    for row in rows {
        kept.push(KeptText {
            message: select_message(conn, &row.message_id)
                .await?
                .ok_or_else(|| corrupt(ENTITY, "message_id"))?,
            kept_bytes: positive_from(row.kept_bytes, "kept_bytes")?,
        });
    }
    Ok(kept)
}
