//! What an opening actor loads, in one read transaction (S3-3 §8.5 step 5).
use crate::prelude::*;

use id_base::{ApprovalId, TurnId};
use session::{ApprovalRecord, MessageRecord, RunningRows, SessionSnapshot, TurnState};
use work_queue::ExecutionAttempt;

use crate::{
    SqliteSessionDb,
    commit::AttemptRow,
    meta::select_meta,
    projection::{
        read_active_approvals, read_all_turns, read_blocks, read_choices, read_message_places,
        read_model_calls, read_open_actions, read_open_summary, read_plan_decisions,
        read_plan_heads, read_root_heads, read_rules, read_running_tool_calls, select_approval,
        select_user_message,
    },
    queue::{read_live_items, select_meta as select_queue_meta},
    state::read_summary,
};

impl SqliteSessionDb {
    pub(crate) async fn load_snapshot(&self) -> StoreResult<SessionSnapshot> {
        let mut tx = self.begin_read().await?;
        let meta = select_meta(&mut tx).await?;
        let summary = read_summary(&mut tx, meta.session_id).await?;
        let rules = read_rules(&mut tx).await?;
        let turns = read_all_turns(&mut tx).await?;
        let roots = read_root_heads(&mut tx).await?;
        let open_summary = read_open_summary(&mut tx).await?;
        let choices = read_choices(&mut tx).await?;
        let plans = read_plan_heads(&mut tx).await?;
        let plan_decisions = read_plan_decisions(&mut tx).await?;
        let messages = read_message_places(&mut tx).await?;
        let running_turn = turns
            .iter()
            .find(|turn| turn.state == TurnState::Running)
            .map(|turn| turn.turn_id);
        let running = match running_turn {
            None => None,
            Some(turn) => Some(RunningRows {
                blocks: read_blocks(&mut tx, turn).await?,
                model_calls: read_model_calls(&mut tx, turn).await?,
                tool_calls: read_running_tool_calls(&mut tx, turn).await?,
                tool_progress: crate::projection::progress::read(&mut tx, turn).await?,
            }),
        };
        let approvals = read_active_approvals(&mut tx).await?;
        let seen_approvals = crate::projection::seen_approval_ids(&mut tx).await?;
        let seen_tool_ids = crate::projection::progress::seen_all(&mut tx).await?;
        let open_actions = read_open_actions(&mut tx).await?;
        let items = read_live_items(&mut tx).await?;
        let attempts = read_started_attempts(&mut tx).await?;
        let queue = select_queue_meta(&mut tx).await?;
        Ok(SessionSnapshot {
            meta,
            summary,
            rules,
            turns,
            roots,
            open_summary,
            choices,
            plans,
            plan_decisions,
            messages,
            running,
            approvals,
            seen_approvals,
            seen_tool_ids,
            open_actions,
            items,
            attempts,
            queue,
        })
    }

    pub(crate) async fn read_user_message(
        &self,
        turn: TurnId,
    ) -> StoreResult<Option<MessageRecord>> {
        let mut tx = self.begin_read().await?;
        select_user_message(&mut tx, turn).await
    }

    pub(crate) async fn read_approval_page(
        &self,
        filter: session::ApprovalListFilter,
        before: Option<event_records::EventSeq>,
        limit: u32,
    ) -> StoreResult<Vec<ApprovalRecord>> {
        let mut tx = self.begin_read().await?;
        crate::projection::list_approvals(&mut tx, filter, before, limit).await
    }

    pub(crate) async fn read_approval(
        &self,
        approval: ApprovalId,
    ) -> StoreResult<Option<ApprovalRecord>> {
        let mut tx = self.begin_read().await?;
        select_approval(&mut tx, approval).await
    }
}

async fn read_started_attempts(conn: &mut SqliteConnection) -> StoreResult<Vec<ExecutionAttempt>> {
    let rows = sqlx::query_as!(
        AttemptRow,
        "SELECT attempt_id, item_id, tool_call_id, action, state FROM execution_attempts
         WHERE state = 'started' ORDER BY attempt_id"
    )
    .fetch_all(&mut *conn)
    .await
    .sql(SessionEntity::Attempt)?;
    rows.into_iter().map(ExecutionAttempt::try_from).collect()
}
