//! Reads a branch newest first through `BranchViewBuilder` (S3-3 §5.2).
use crate::prelude::*;

use id_base::TurnId;
use session::{BranchLimits, BranchTurn, BranchView, BranchViewBuilder, BudgetStep};

use crate::{
    SqliteSessionDb,
    error::{corrupt, not_found},
    projection::{read_blocks, read_messages, read_tool_calls, select_turn},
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
