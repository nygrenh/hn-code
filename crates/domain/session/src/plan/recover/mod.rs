//! The recovery transaction (S3-1 §2.7, S3-3 §3.5). Nothing is re-run.
use crate::prelude::*;

use event_records::{
    BlobRef, BlockAbortReason, BoundedText, BoundedVec, ModelCallStatus, RecoveryReason, ToolStatus,
};
use id_base::ToolCallId;
use time_base::Timestamp;
use work_queue::{Actor, Attribution, ExecutionAttempt, InterruptReason};

use crate::{
    ApprovalResolution, IdSource, PlannedCommit, Recovered, Session, TurnEnd, WorkspaceActionEnd,
    WorkspaceActionFinished,
    convert::{queue_error, record_error},
};

use super::complete::{Closing, close_running, finish_event};

/// A running tool's spool, attached as truncated output when it is interrupted.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SpooledOutput {
    /// The call.
    pub tool_call_id: ToolCallId,
    /// The spool moved to a blob, durable before the recovery commit.
    pub output: BlobRef,
    /// Its preview.
    pub preview: BoundedText<4096>,
}

/// What an opening actor found.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecoveryInput {
    /// Why items are interrupted.
    pub reason: InterruptReason,
    /// `Recovered.reason`: crash unless the previous holder closed cleanly.
    pub recovery_reason: RecoveryReason,
    /// The fence before this activation.
    pub prior_fence: u64,
    /// `execution_attempts` rows in state `started`.
    pub attempts: Vec<ExecutionAttempt>,
    /// Spools of tool calls that were running.
    pub spools: Vec<SpooledOutput>,
    /// When.
    pub at: Timestamp,
}

impl Session {
    /// Plans recovery: `Recovered`, then per executing item its completion records with
    /// `interrupted`, the items to Interrupted and every started attempt closed.
    ///
    /// `effects` is `possible` iff the item has a started attempt. Queued items stay queued
    /// and undelivered steer items revert in place.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::LimitExceeded`] above the event's item bound, and the errors of the
    /// queue, builder and `ids`.
    pub fn recover(
        &self,
        input: &RecoveryInput,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let at = input.at;
        let by = Attribution {
            by: Actor::Master,
            at,
        };
        let plan = self
            .queue
            .plan_recovery(&input.attempts, input.reason, by)
            .map_err(queue_error)?;
        let mut builder = self.begin(at);
        let items = plan.items().iter().map(|item| item.item).collect();
        builder.event(
            ids.event_id()?,
            Actor::Master,
            Recovered {
                reason: input.recovery_reason,
                prior_fence: input.prior_fence,
                items: BoundedVec::new(items).map_err(record_error)?,
            },
        )?;
        for recovered in plan.items() {
            let effects = recovered.interruption.effects;
            let running = self
                .state
                .running()
                .filter(|running| running.item_id() == recovered.item);
            if let Some(running) = running {
                close_running(
                    &mut builder,
                    &Closing {
                        blocks: &[],
                        abort: BlockAbortReason::Interrupted,
                        tool: ToolStatus::Interrupted,
                        approval: ApprovalResolution::Interrupted,
                        model: ModelCallStatus::Interrupted,
                        spools: &input.spools,
                        approval_by: Actor::Master,
                    },
                    ids,
                )?;
                finish_event(
                    &mut builder,
                    running.turn_id(),
                    TurnEnd::Interrupted {
                        effects,
                        reason: input.reason,
                    },
                    false,
                    0,
                    0,
                    Actor::Master,
                    ids,
                )?;
            }
            if let Some(open) = self.state.open_action(recovered.item) {
                builder.event(
                    ids.event_id()?,
                    Actor::Master,
                    WorkspaceActionFinished {
                        item_id: recovered.item,
                        action: open.action,
                        end: WorkspaceActionEnd::Interrupted { effects },
                        exit_code: None,
                        revision_before: None,
                        revision_after: None,
                        output: None,
                        output_preview: BoundedText::default(),
                        diff: None,
                        duration_ms: 0,
                    },
                )?;
            }
        }
        let attempts = plan.attempts_to_close().to_vec();
        builder.queue_all(plan.into_mutations());
        for attempt in attempts {
            builder.attempt_finished(attempt);
        }
        builder.finish()
    }
}
