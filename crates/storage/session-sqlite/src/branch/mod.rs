//! Reads a branch newest first through `BranchViewBuilder` (S3-3 §5.2).
use crate::prelude::*;

use id_base::TurnId;
use session::{
    BranchLimits, BranchTurn, BranchView, BranchViewBuilder, BudgetStep, ModelCallRecord,
    RoundRecord,
};

use crate::{
    SqliteSessionDb,
    error::{corrupt, not_found},
    projection::{read_blocks, read_messages, read_model_calls, read_tool_calls, select_turn},
};

const ENTITY: SessionEntity = SessionEntity::Turn;

impl SqliteSessionDb {
    pub(crate) async fn read_branch(
        &self,
        leaf: TurnId,
        limits: BranchLimits,
    ) -> StoreResult<BranchView> {
        let mut tx = self.begin_read().await?;
        let mut builder = BranchViewBuilder::new(limits);
        let mut turn = Some(
            select_turn(&mut tx, leaf)
                .await?
                .ok_or_else(|| not_found(ENTITY))?,
        );
        while let Some(record) = turn {
            let id = record.turn_id;
            let parent = record.parent_turn_id;
            let branch = BranchTurn {
                turn: record,
                messages: read_messages(&mut tx, id).await?,
                blocks: read_blocks(&mut tx, id).await?,
                tool_calls: read_tool_calls(&mut tx, id).await?,
                rounds: completed_rounds(read_model_calls(&mut tx, id).await?),
            };
            if builder.push(branch) == BudgetStep::Exhausted {
                break;
            }
            turn = match parent {
                None => None,
                Some(parent) => Some(
                    select_turn(&mut tx, parent)
                        .await?
                        .ok_or_else(|| corrupt(ENTITY, "parent_turn_id"))?,
                ),
            };
        }
        Ok(builder.finish())
    }
}

/// Keeps the completed calls; an open call has no replay state yet.
fn completed_rounds(calls: Vec<ModelCallRecord>) -> Vec<RoundRecord> {
    calls
        .into_iter()
        .filter(|call| call.completed_seq.is_some())
        .map(|call| RoundRecord {
            round: call.round,
            finish_reason: call.finish_reason,
            replay: call.replay,
            intent_count: call.intent_count.unwrap_or_default(),
            admission: call.admission,
        })
        .collect()
}
