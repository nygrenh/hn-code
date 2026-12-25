//! Writes `ProjectionChange`s to their tables. Rebuild and commit share this path.
use crate::prelude::*;

use session::ProjectionChange as Change;

use crate::error::corrupt;

pub(crate) use approval::{
    list_approvals, read_active_approvals, seen_approval_ids, select_approval,
};
pub(crate) use block::read_blocks;
pub(crate) use choice::read_choices;
pub(crate) use context_root::{read_root_heads, read_root_view};
pub(crate) use message::{read_message_places, read_messages, select_user_message};
pub(crate) use model_call::read_model_calls;
pub(crate) use plan::{read_plan_decisions, read_plan_heads, read_plan_text};
pub(crate) use rule::{matcher_columns, read_rules};
pub(crate) use summary::{read_failed_attempt, read_open_summary};
pub(crate) use tool::progress;
pub(crate) use tool::{read_running_tool_calls, read_tool_calls, select_tool_call};
pub(crate) use turn::{read_all_turns, select_parent_turn, select_turn};
pub(crate) use workspace::read_open_actions;

mod approval;
mod block;
mod choice;
mod context_root;
mod message;
mod model_call;
mod plan;
mod rule;
mod summary;
mod tool;
mod turn;
mod workspace;

/// Applies one change. The `session_state` changes have no row work here, because
/// that row is written whole from the commit's summary.
pub(crate) async fn apply_change(conn: &mut SqliteConnection, change: &Change) -> StoreResult<()> {
    match change {
        Change::SessionInitialized(_)
        | Change::TitleChanged { .. }
        | Change::PolicyChanged { .. }
        | Change::ActiveLeafChanged { .. } => Ok(()),
        Change::RuleAdded(record) => rule::insert(conn, record).await,
        Change::RuleRemoved {
            rule_id,
            removed_seq,
        } => rule::remove(conn, *rule_id, *removed_seq).await,
        Change::TurnInserted(turn) => turn::insert(conn, turn).await,
        Change::TurnUsage {
            turn_id,
            rounds,
            usage,
            answered: _,
        } => turn::set_usage(conn, *turn_id, *rounds, *usage).await,
        Change::TurnStartsChanged {
            turn_id,
            entry,
            exit,
        } => turn::set_starts(conn, *turn_id, *entry, *exit).await,
        Change::SummaryInserted(record) => summary::insert(conn, record).await,
        Change::SummaryEnded {
            summary_id,
            end,
            ended_seq,
        } => summary::end(conn, *summary_id, end, *ended_seq).await,
        Change::SummaryChoiceInserted(record) => choice::insert(conn, record).await,
        Change::SummaryChoiceEnded {
            choice_id,
            resolution,
        } => choice::end(conn, *choice_id, *resolution).await,
        Change::ContextRootInserted(record) => context_root::insert(conn, record).await,
        Change::PlanInserted(plan) => plan::insert(conn, plan).await,
        Change::PlanDecisionInserted(record) => plan::insert_decision(conn, record).await,
        Change::TurnEnded(ended) => turn::end(conn, ended).await,
        Change::MessageInserted(message) => message::insert(conn, message).await,
        Change::BlockInserted(block) => block::insert(conn, block).await,
        Change::BlockEnded {
            block_id,
            state,
            partial,
            content,
            ended_seq,
        } => {
            block::end(
                conn,
                *block_id,
                *state,
                *partial,
                content.as_ref(),
                *ended_seq,
            )
            .await
        }
        Change::ModelCallInserted(call) => model_call::insert(conn, call).await,
        Change::ModelCallEnded {
            event,
            completed_seq,
        } => model_call::end(conn, event, *completed_seq).await,
        Change::ModelAdmissionClosed { event, closed_seq } => {
            model_call::close_admission(conn, event, *closed_seq).await
        }
        Change::ToolProgressChanged { turn_id, progress } => {
            tool::progress::write(conn, *turn_id, progress).await
        }
        Change::ToolCallInserted(call) => tool::insert(conn, call).await,
        Change::ToolCallAwaitingApproval { tool_call_id } => {
            tool::set_awaiting(conn, *tool_call_id).await
        }
        Change::ToolCallAnswered { tool_call_id } => tool::set_answered(conn, *tool_call_id).await,
        Change::ToolCallRunning {
            tool_call_id,
            started_seq,
            deadline_class,
            deadline_ms,
            ..
        } => {
            tool::set_running(
                conn,
                *tool_call_id,
                *started_seq,
                *deadline_class,
                *deadline_ms,
            )
            .await
        }
        Change::ToolCallEnded {
            event,
            completed_seq,
        } => tool::end(conn, event, *completed_seq).await,
        Change::ApprovalInserted(approval) => approval::insert(conn, approval).await,
        Change::ApprovalEnded {
            event,
            resolved_seq,
            resolved_at,
            resolved_by,
        } => approval::end(conn, event, *resolved_seq, *resolved_at, *resolved_by).await,
        Change::WorkspaceActionInserted(action) => workspace::insert_action(conn, action).await,
        Change::WorkspaceActionEnded {
            event,
            finished_seq,
        } => workspace::end_action(conn, event, *finished_seq).await,
    }
}

/// An update that names an absent or finished row means the projection is wrong.
#[track_caller]
fn one_row(changed: u64, entity: SessionEntity, detail: &'static str) -> StoreResult<()> {
    if changed == 1 {
        Ok(())
    } else {
        Err(corrupt(entity, detail))
    }
}
