//! The recovery transaction (S3-1 §2.7, S3-3 §3.5). Nothing is re-run.
use crate::prelude::*;

use event_records::{
    BlobRef, BlockAbortReason, BoundedText, BoundedVec, ModelCallStatus, RecoveryReason, ToolStatus,
};
use id_base::{ItemId, ToolCallId};
use time_base::Timestamp;
use work_queue::{Actor, Attribution, ExecutionAttempt, InterruptReason};

use crate::{
    ApprovalResolution, FailedSummary, IdSource, PlannedCommit, Recovered, Session, SummaryFailure,
    TurnEnd, WorkspaceActionEnd, WorkspaceActionFinished,
    convert::{queue_error, record_error},
};

use super::{
    complete::{Closing, close_running, finish_event},
    summary::fail_run,
};

/// Whose output a spool holds.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SpoolOwner {
    /// A tool call of the running turn.
    ToolCall(ToolCallId),
    /// A running workspace item.
    Item(ItemId),
}

/// A running call's or workspace item's spool, attached as truncated output when it
/// is interrupted.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SpooledOutput {
    /// Whose output it is.
    pub owner: SpoolOwner,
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
    /// Spools of tool calls and workspace items that were running.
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
            .plan_recovery_with_turn_effects(
                &input.attempts,
                input.reason,
                by,
                self.state.running().map(|run| {
                    (
                        run.item_id(),
                        if run.world_changing_started() {
                            work_queue::Effects::Possible
                        } else {
                            work_queue::Effects::None
                        },
                    )
                }),
            )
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
                        round_cutoff: event_records::RoundCutoff::Interrupted,
                        blocks: &[],
                        abort: BlockAbortReason::Interrupted,
                        tool: ToolStatus::Interrupted,
                        approval: ApprovalResolution::Interrupted,
                        model: ModelCallStatus::Interrupted,
                        summary: SummaryFailure::Interrupted,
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
                    None,
                    Actor::Master,
                    ids,
                )?;
            }
            let command = self
                .state
                .open_summary()
                .filter(|open| open.item_id == recovered.item && open.is_command());
            if let Some(open) = command {
                let failed = FailedSummary::unmeasured(SummaryFailure::Interrupted);
                fail_run(&mut builder, &open, failed, Actor::Master, ids)?;
            }
            if self.state.open_action(recovered.item).is_some() {
                let spool = input
                    .spools
                    .iter()
                    .find(|spool| spool.owner == SpoolOwner::Item(recovered.item));
                builder.event(
                    ids.event_id()?,
                    Actor::Master,
                    WorkspaceActionFinished {
                        item_id: recovered.item,
                        end: WorkspaceActionEnd::Interrupted { effects },
                        exit_code: None,
                        output: spool.map(|spool| spool.output.clone()),
                        output_preview: spool
                            .map_or_else(BoundedText::default, |spool| spool.preview.clone()),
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
