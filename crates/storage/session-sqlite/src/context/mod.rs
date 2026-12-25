//! Reads what a request starts from, newest turn first through `ContextReader`.
use crate::prelude::*;

use id_base::TurnId;
use session::{
    BranchTurn, ContextReader, ContextView, ModelCallRecord, ReadFrom, ReadStep, RoundRecord,
    RoundUsage, ThinkingRead, TurnRecord,
};

use crate::{
    SqliteSessionDb,
    error::{corrupt, not_found},
    projection::{
        read_blocks, read_failed_attempt, read_messages, read_model_calls, read_plan_text,
        read_root_view, read_tool_calls, select_turn,
    },
};

const ENTITY: SessionEntity = SessionEntity::Turn;

impl SqliteSessionDb {
    pub(crate) async fn read_context_of(
        &self,
        leaf: TurnId,
        from: ReadFrom,
        thinking: ThinkingRead,
    ) -> StoreResult<ContextView> {
        let mut tx = self.begin_read().await?;
        let record = select_turn(&mut tx, leaf)
            .await?
            .ok_or_else(|| not_found(ENTITY))?;
        let start = match from {
            ReadFrom::Exit => record.exit.root,
            ReadFrom::Root(root) => root,
        };
        let root = match start {
            None => None,
            Some(root) => Some(read_root_view(&mut tx, root).await?),
        };
        let mut reader = ContextReader::new(thinking, root);
        let mut step = reader.start(leaf);
        while let ReadStep::Turn(turn) = step {
            let record = select_turn(&mut tx, turn)
                .await?
                .ok_or_else(|| corrupt(ENTITY, "parent_turn_id"))?;
            step = reader.push(branch_turn(&mut tx, record).await?)?;
        }
        let mut failed = None;
        for turn in reader.turns() {
            failed = read_failed_attempt(&mut tx, turn.turn.turn_id, start).await?;
            if failed.is_some() {
                break;
            }
        }
        Ok(reader.finish(failed))
    }

    pub(crate) async fn read_one_turn(&self, turn: TurnId) -> StoreResult<BranchTurn> {
        let mut tx = self.begin_read().await?;
        let record = select_turn(&mut tx, turn)
            .await?
            .ok_or_else(|| not_found(ENTITY))?;
        let mut turn = branch_turn(&mut tx, record).await?;
        turn.retain_sent(ThinkingRead::Skip);
        Ok(turn)
    }
}

async fn branch_turn(conn: &mut SqliteConnection, turn: TurnRecord) -> StoreResult<BranchTurn> {
    let id = turn.turn_id;
    let plan = match turn.plan_id {
        None => None,
        Some(plan) => Some(read_plan_text(conn, plan).await?),
    };
    Ok(BranchTurn {
        turn,
        covered_rounds: 0,
        plan,
        messages: read_messages(conn, id).await?,
        blocks: read_blocks(conn, id).await?,
        tool_calls: read_tool_calls(conn, id).await?,
        rounds: completed_rounds(read_model_calls(conn, id).await?),
    })
}

/// Keeps the completed calls; an open call has no replay state yet.
fn completed_rounds(calls: Vec<ModelCallRecord>) -> Vec<RoundRecord> {
    calls
        .into_iter()
        .filter(|call| call.completed_seq.is_some())
        .map(|call| RoundRecord {
            round: call.round,
            finish_reason: call.finish_reason,
            error_class: call.error_class,
            replay: call.replay,
            intent_count: call.intent_count.unwrap_or_default(),
            admission: call.admission,
            measured: RoundUsage {
                root: call.context_root_id,
                profile_id: call.profile_id,
                model: call.model,
                context_bytes: call.context_bytes,
                usage: call.usage.unwrap_or_default(),
            },
        })
        .collect()
}
