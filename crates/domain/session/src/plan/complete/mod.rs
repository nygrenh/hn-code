//! Turn completion: the final events and the item's terminal state in one commit.
use crate::prelude::*;

use event_records::{
    BlockAbortReason, BoundedText, Content, DiffSummary, ModelCallStatus, ReplyCut,
    SeenFilesUpdate, StopResult, ToolStatus, Usage,
};
use id_base::{BlockId, ItemId};
use time_base::Timestamp;
use work_queue::{
    Actor, Attribution, Effects, EndedBy, FailureClass, FailureMessage, FinishOutcome, StateKind,
};

use crate::{
    ApprovalResolution, ApprovalResolved, BlockAborted, BlockCompleted, CommitBuilder,
    FailedSummary, IdSource, ModelCallCompleted, PlannedCommit, Session, SpoolOwner, SpooledOutput,
    StopApplied, SummaryFailure, ToolCallCompleted, TurnEnd, TurnFinished, convert::queue_error,
    failure::violated,
};

/// How a running turn ended. Interruption is planned by recovery alone.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CompletionPath {
    /// Finished normally.
    Completed,
    /// Failed.
    Failed {
        /// The class.
        class: FailureClass,
        /// A sanitised message.
        message: Option<FailureMessage>,
        /// The provider's own error text: untrusted, shown only as a quote.
        detail: Option<BoundedText<512>>,
    },
    /// Drained after a Stop.
    Stopped {
        /// The drain deadline expired and the child was aborted.
        drain_timeout: bool,
    },
    /// The last reply was cut off.
    CutOff {
        /// What cut it.
        cut: ReplyCut,
    },
}

/// The Stop that reached an item.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StopOrigin {
    /// The Stop row.
    pub stop_item: ItemId,
    /// The stopper.
    pub by: Actor,
}

/// An open block's last content, to complete it as partial.
#[derive(Clone, Eq, PartialEq)]
pub struct OpenBlockEnd {
    /// The block.
    pub block: BlockId,
    /// What the buffer held; blocks not listed are aborted.
    pub content: Content,
}
debug_fields!(OpenBlockEnd: block);

/// What the actor knows when a turn's child returned.
#[derive(Clone, Debug)]
pub struct Completion {
    /// The running turn's item.
    pub item: ItemId,
    /// How it ended.
    pub path: CompletionPath,
    /// The Stop, required while the item is Stopping.
    pub stop: Option<StopOrigin>,
    /// Open blocks with content to keep.
    pub open_blocks: Vec<OpenBlockEnd>,
    /// Retained output for open calls, published before closing the turn.
    pub spools: Vec<SpooledOutput>,
    /// Active time, excluding approval waits.
    pub active_ms: u64,
    /// Wall time.
    pub wall_ms: u64,
    /// Files changed in the project folder.
    pub changes: Option<DiffSummary>,
    /// Physical work of the turn has not ended: what is still open closes `Interrupted`.
    pub cleanup_incomplete: bool,
    /// When.
    pub at: Timestamp,
}

/// How [`close_running`] ends whatever the turn left open.
pub(super) struct Closing<'a> {
    pub(super) round_cutoff: event_records::RoundCutoff,
    pub(super) blocks: &'a [OpenBlockEnd],
    pub(super) abort: BlockAbortReason,
    pub(super) tool: ToolStatus,
    pub(super) approval: ApprovalResolution,
    pub(super) model: ModelCallStatus,
    pub(super) summary: SummaryFailure,
    pub(super) spools: &'a [SpooledOutput],
    pub(super) approval_by: Actor,
}

/// Writes the closing events: blocks, then approval, tools and the model call.
pub(super) fn close_running(
    builder: &mut CommitBuilder<'_>,
    closing: &Closing<'_>,
    ids: &mut dyn IdSource,
) -> Result<(), Error> {
    let Some(running) = builder.session().state().running().cloned() else {
        return Ok(());
    };
    let turn_id = running.turn_id();
    if let Some(open) = builder.session().state().open_summary() {
        let failed = FailedSummary::unmeasured(closing.summary);
        super::summary::fail_run(builder, &open, failed, Actor::Master, ids)?;
    }
    for block_id in running.open_blocks().iter().copied() {
        let kept = closing.blocks.iter().find(|end| end.block == block_id);
        match kept {
            Some(end) => builder.event(
                ids.event_id()?,
                Actor::Master,
                BlockCompleted {
                    turn_id,
                    block_id,
                    content: end.content.clone(),
                    partial: true,
                },
            )?,
            None => builder.event(
                ids.event_id()?,
                Actor::Master,
                BlockAborted {
                    turn_id,
                    block_id,
                    reason: closing.abort,
                },
            )?,
        };
    }
    for approval_id in running.pending_approvals().collect::<Vec<_>>() {
        let entry = builder
            .session()
            .state()
            .approval(approval_id)
            .copied()
            .ok_or_else(|| violated(ValidationRule::ApprovalMismatch))?;
        builder.event(
            ids.event_id()?,
            closing.approval_by,
            ApprovalResolved {
                approval_id,
                turn_id,
                tool_call_id: entry.tool_call_id,
                resolution: closing.approval,
                reason: None,
            },
        )?;
    }
    let mut open: Vec<_> = running
        .tools()
        .iter()
        .map(|(id, tool)| {
            (
                tool.parent.is_none(),
                tool.round,
                tool.ordinal,
                *id,
                tool.attempt.is_some() && tool.effects.bits() & !33 != 0,
                tool.attempt.is_some(),
                tool.environment,
            )
        })
        .collect();
    open.sort_unstable();
    for (_, _, _, tool_call_id, started, launched, environment) in open {
        let resolution = builder
            .session()
            .state()
            .running()
            .and_then(|run| run.tools().get(&tool_call_id))
            .and_then(|tool| tool.resolution);
        let status = match resolution {
            Some(ApprovalResolution::Denied) => ToolStatus::Denied,
            Some(ApprovalResolution::TimedOut) => ToolStatus::ApprovalTimedOut,
            Some(ApprovalResolution::CancelledByStop) => ToolStatus::Cancelled,
            _ => closing.tool,
        };
        let child_digest = builder
            .session()
            .state()
            .running()
            .and_then(|run| run.tools().get(&tool_call_id))
            .filter(|tool| tool.decision == crate::ToolDecision::Delegated)
            .map(|tool| tool.digest.clone());
        let spool = closing
            .spools
            .iter()
            .find(|spool| spool.owner == SpoolOwner::ToolCall(tool_call_id));
        builder.event(
            ids.event_id()?,
            Actor::Master,
            ToolCallCompleted {
                turn_id,
                tool_call_id,
                status,
                exit_code: None,
                summary: BoundedText::default(),
                output: spool.map(|spool| spool.output.clone()),
                output_preview: spool
                    .map_or_else(BoundedText::default, |spool| spool.preview.clone()),
                output_truncated: spool.is_some(),
                diff: None,
                duration_ms: None,
                child_digest: child_digest.clone(),
                capture: spool
                    .map(|spool| event_records::ToolCapture {
                        state: event_records::CaptureState::Incomplete,
                        retained_start: 0,
                        retained_bytes: spool.output.size,
                        total_bytes: None,
                        loss: Some(event_records::CaptureLoss::Interrupted),
                        inline: None,
                    })
                    .or_else(|| {
                        launched.then_some(event_records::ToolCapture {
                            state: event_records::CaptureState::Missing,
                            retained_start: 0,
                            retained_bytes: 0,
                            total_bytes: None,
                            loss: Some(event_records::CaptureLoss::Unavailable),
                            inline: None,
                        })
                    }),
                result: None,
                store_manifest: None,
                seen_files: if launched && child_digest.is_some() {
                    SeenFilesUpdate::Lost
                } else {
                    SeenFilesUpdate::Unchanged
                },
                environment,
                // A started call may have had effects before it was cut off.
                partial_effects: if started
                    || child_digest.as_ref().is_some_and(|digest| {
                        digest.world_changing_started
                            || digest.partial_effects == event_records::Effects::Possible
                    }) {
                    Effects::Possible
                } else {
                    Effects::None
                },
            },
        )?;
    }
    if let Some(round) = running.open_round() {
        builder.event(
            ids.event_id()?,
            Actor::Master,
            ModelCallCompleted {
                turn_id,
                round,
                status: closing.model,
                finish_reason: None,
                intent_count: 0,
                error_class: None,
                usage: Usage::default(),
                latency_ms: 0,
                first_event_ms: None,
                served_model: None,
                served_provider: None,
                replay: None,
            },
        )?;
    }
    if let Some(running) = builder.session().state().running()
        && !running.admission_closed()
    {
        let admitted = running.admitted_count();
        let cutoff =
            (admitted < running.intent_count()).then_some(if running.permission_cutoff() {
                event_records::RoundCutoff::PermissionDenied
            } else {
                closing.round_cutoff
            });
        let round = running.rounds();
        builder.event(
            ids.event_id()?,
            Actor::Master,
            crate::RoundAdmissionClosed {
                turn_id,
                round,
                admission: event_records::RoundAdmission { admitted, cutoff },
            },
        )?;
    }
    Ok(())
}

impl Session {
    /// Plans turn completion for the succeeded, failed, stopped and drain-timeout paths.
    ///
    /// Closes what is still open, then writes `TurnFinished`, `StopApplied` after a Stop,
    /// and the item's terminal state, reverting undelivered steer items.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Validation`] with `TurnNotRunning` when `item` is not the running turn's,
    /// [`ErrorKind::InvalidValue`] for a Stopping item without [`Completion::stop`] or a
    /// stopped path without one, [`ErrorKind::Queue`] for an illegal transition (only a
    /// Stopping item can stop), and the errors of the builder and `ids`.
    pub fn complete_turn(
        &self,
        completion: Completion,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let Completion {
            item,
            path,
            stop,
            open_blocks,
            spools,
            active_ms,
            wall_ms,
            changes,
            cleanup_incomplete: unresolved,
            at,
        } = completion;
        let turn_id = self
            .state
            .running()
            .filter(|running| running.item_id() == item)
            .ok_or_else(|| violated(ValidationRule::TurnNotRunning))?
            .turn_id();
        let stopping = self
            .queue
            .item(item)
            .is_some_and(|row| row.state().kind() == StateKind::Stopping);
        let stop = stop.filter(|_| stopping);
        if stopping && stop.is_none() {
            return Err(missing_stop());
        }
        let stopper = stop.map_or(Actor::Master, |stop| stop.by);
        let effects = if self
            .state
            .running()
            .is_some_and(|run| run.world_changing_started())
        {
            Effects::Possible
        } else {
            Effects::None
        };
        let (end, result, cleanup_incomplete, outcome) = match path {
            CompletionPath::Completed => (
                TurnEnd::Completed,
                StopResult::CompletedFirst,
                false,
                FinishOutcome::Succeeded,
            ),
            CompletionPath::Failed {
                class,
                message,
                detail,
            } => (
                TurnEnd::Failed {
                    class,
                    effects,
                    message: message
                        .as_ref()
                        .map(|message| BoundedText::truncated(message.as_str())),
                    detail,
                },
                StopResult::FailedFirst,
                false,
                FinishOutcome::Failed { class, message },
            ),
            CompletionPath::CutOff { cut } => {
                let end = TurnEnd::CutOff { cut };
                let class = end.item_failure().unwrap_or(FailureClass::Internal);
                let outcome = FinishOutcome::Failed {
                    class,
                    message: None,
                };
                (end, StopResult::FailedFirst, false, outcome)
            }
            CompletionPath::Stopped { drain_timeout } => {
                let origin = stop.ok_or_else(missing_stop)?;
                (
                    TurnEnd::Stopped {
                        effects,
                        stop_item_id: Some(origin.stop_item),
                    },
                    if drain_timeout {
                        StopResult::DrainTimeout
                    } else {
                        StopResult::Stopped
                    },
                    drain_timeout,
                    FinishOutcome::Stopped {
                        by: EndedBy {
                            actor: origin.by,
                            stop_item: Some(origin.stop_item),
                        },
                    },
                )
            }
        };
        let cleanup_incomplete = cleanup_incomplete || unresolved;
        let over_budget = matches!(
            &end,
            TurnEnd::Failed { class, .. } if *class == FailureClass::TurnBudgetExceeded
        );
        let mut builder = self.begin(at);
        close_running(
            &mut builder,
            &Closing {
                round_cutoff: if stopping {
                    event_records::RoundCutoff::Stop
                } else if over_budget {
                    event_records::RoundCutoff::Budget
                } else {
                    event_records::RoundCutoff::Failure
                },
                blocks: &open_blocks,
                abort: if stopping {
                    BlockAbortReason::StoppedEmpty
                } else {
                    BlockAbortReason::ProviderError
                },
                tool: if cleanup_incomplete {
                    ToolStatus::Interrupted
                } else {
                    ToolStatus::Cancelled
                },
                approval: if stopping || over_budget {
                    ApprovalResolution::CancelledByStop
                } else {
                    ApprovalResolution::Interrupted
                },
                model: ModelCallStatus::Cancelled,
                summary: if stopping {
                    SummaryFailure::Stopped
                } else {
                    SummaryFailure::Interrupted
                },
                spools: &spools,
                approval_by: stopper,
            },
            ids,
        )?;
        finish_event(
            &mut builder,
            turn_id,
            end,
            cleanup_incomplete,
            active_ms,
            wall_ms,
            changes,
            stopper,
            ids,
        )?;
        if let Some(origin) = stop {
            builder.event(
                ids.event_id()?,
                Actor::Master,
                StopApplied {
                    stop_item_id: origin.stop_item,
                    item_id: item,
                    result,
                    cleanup_incomplete,
                },
            )?;
        }
        let by = Attribution {
            by: Actor::Master,
            at,
        };
        let mutations = self.queue.finish(item, outcome, by).map_err(queue_error)?;
        builder.queue_all(mutations);
        builder.finish()
    }
}

/// Writes `TurnFinished` with the totals the projection has accumulated.
#[expect(clippy::too_many_arguments, reason = "private helper for two plans")]
pub(super) fn finish_event(
    builder: &mut CommitBuilder<'_>,
    turn_id: id_base::TurnId,
    end: TurnEnd,
    cleanup_incomplete: bool,
    active_ms: u64,
    wall_ms: u64,
    changes: Option<DiffSummary>,
    actor: Actor,
    ids: &mut dyn IdSource,
) -> Result<(), Error> {
    let (rounds, usage) = builder
        .session()
        .state()
        .tree()
        .turn(turn_id)
        .map_or((0, Usage::default()), |turn| (turn.rounds, turn.usage));
    let actor = if matches!(end, TurnEnd::Stopped { .. }) {
        actor
    } else {
        Actor::Master
    };
    builder.event(
        ids.event_id()?,
        actor,
        TurnFinished {
            turn_id,
            end,
            cleanup_incomplete,
            rounds,
            usage,
            active_ms,
            wall_ms,
            changes,
        },
    )?;
    Ok(())
}

fn missing_stop() -> Error {
    session_err!(
        InvalidValue { field: "stop" },
        "a stopping item needs its stop"
    )
}
