//! `plans` and `plan_decisions`.
use crate::prelude::*;

use id_base::PlanId;
use session::{PlanDecision, PlanDecisionRecord, PlanHead, PlanRecord, PlanText};

use crate::{
    columns::{
        ActorColumns, actor_from, blob, bounded, bytes_from, optional_blob, optional_bytes_from,
        optional_text_from, seq, seq_from,
    },
    error::corrupt,
};

const ENTITY: SessionEntity = SessionEntity::Plan;

struct HeadRow {
    plan_id: Vec<u8>,
    turn_id: Vec<u8>,
    revises_plan_id: Option<Vec<u8>>,
    title: String,
    proposed_seq: i64,
}

impl TryFrom<HeadRow> for PlanHead {
    type Error = session::Error;

    fn try_from(row: HeadRow) -> StoreResult<Self> {
        Ok(Self {
            plan_id: bytes_from(&row.plan_id, ENTITY, "plan_id")?,
            turn_id: bytes_from(&row.turn_id, ENTITY, "turn_id")?,
            revises: optional_bytes_from(
                row.revises_plan_id.as_deref(),
                ENTITY,
                "revises_plan_id",
            )?,
            title: bounded(row.title, ENTITY, "title")?,
            proposed_seq: seq_from(row.proposed_seq, ENTITY, "proposed_seq")?,
        })
    }
}

struct DecisionRow {
    decided_seq: i64,
    plan_id: Vec<u8>,
    leaf_turn_id: Vec<u8>,
    decision: String,
    start: Option<String>,
    start_item_id: Option<Vec<u8>>,
    decided_by_kind: String,
    decided_by_device: Option<Vec<u8>>,
}

impl TryFrom<DecisionRow> for PlanDecisionRecord {
    type Error = session::Error;

    fn try_from(row: DecisionRow) -> StoreResult<Self> {
        let start = optional_text_from(row.start.as_deref(), ENTITY, "start")?;
        let item = optional_bytes_from(row.start_item_id.as_deref(), ENTITY, "start_item_id")?;
        let decision = match (row.decision.as_str(), start, item) {
            ("accepted", Some(start), Some(item)) => PlanDecision::Accepted { start, item },
            ("rejected", None, None) => PlanDecision::Rejected,
            _ => return Err(corrupt(ENTITY, "decision")),
        };
        Ok(Self {
            plan_id: bytes_from(&row.plan_id, ENTITY, "plan_id")?,
            leaf: bytes_from(&row.leaf_turn_id, ENTITY, "leaf_turn_id")?,
            decision,
            decided_by: actor_from(
                &row.decided_by_kind,
                row.decided_by_device.as_deref(),
                ENTITY,
                "decided_by",
            )?,
            decided_seq: seq_from(row.decided_seq, ENTITY, "decided_seq")?,
        })
    }
}

pub(super) async fn insert(conn: &mut SqliteConnection, plan: &PlanRecord) -> StoreResult<()> {
    let id = blob(&plan.plan_id);
    let turn = blob(&plan.turn_id);
    let call = blob(&plan.tool_call_id);
    let revises = optional_blob(plan.revises.as_ref());
    let title = plan.draft.title();
    let body = plan.draft.body();
    let proposed = seq(plan.proposed_seq)?;
    sqlx::query!(
        "INSERT INTO plans
           (plan_id, turn_id, tool_call_id, revises_plan_id, title, body, proposed_seq)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        id,
        turn,
        call,
        revises,
        title,
        body,
        proposed,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

pub(super) async fn insert_decision(
    conn: &mut SqliteConnection,
    record: &PlanDecisionRecord,
) -> StoreResult<()> {
    let decided = seq(record.decided_seq)?;
    let plan = blob(&record.plan_id);
    let leaf = blob(&record.leaf);
    let (decision, start, item) = match &record.decision {
        PlanDecision::Accepted { start, item } => {
            ("accepted", Some(start.as_str()), Some(blob(item)))
        }
        PlanDecision::Rejected => ("rejected", None, None),
    };
    let actor = ActorColumns::from(record.decided_by);
    sqlx::query!(
        "INSERT INTO plan_decisions
           (decided_seq, plan_id, leaf_turn_id, decision, start, start_item_id,
            decided_by_kind, decided_by_device)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        decided,
        plan,
        leaf,
        decision,
        start,
        item,
        actor.kind,
        actor.device,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

/// Reads every plan without its text, oldest first.
pub(crate) async fn read_plan_heads(conn: &mut SqliteConnection) -> StoreResult<Vec<PlanHead>> {
    let rows = sqlx::query_as!(
        HeadRow,
        "SELECT plan_id, turn_id, revises_plan_id, title, proposed_seq
         FROM plans ORDER BY proposed_seq"
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    rows.into_iter().map(PlanHead::try_from).collect()
}

/// Reads the latest decision of each plan.
pub(crate) async fn read_plan_decisions(
    conn: &mut SqliteConnection,
) -> StoreResult<Vec<PlanDecisionRecord>> {
    let rows = sqlx::query_as!(
        DecisionRow,
        "SELECT decided_seq, plan_id, leaf_turn_id, decision, start, start_item_id,
                decided_by_kind, decided_by_device
         FROM plan_decisions AS d
         WHERE NOT EXISTS (SELECT 1 FROM plan_decisions AS later
                           WHERE later.plan_id = d.plan_id AND later.decided_seq > d.decided_seq)
         ORDER BY decided_seq"
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    rows.into_iter().map(PlanDecisionRecord::try_from).collect()
}

/// Reads the text of a plan another row points to; a missing one is corrupt.
pub(crate) async fn read_plan_text(
    conn: &mut SqliteConnection,
    plan: PlanId,
) -> StoreResult<PlanText> {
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
