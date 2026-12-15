//! Turn completion: the final events and the item's terminal state in one commit.
use crate::prelude::*;

use event_records::{
    BlockAbortReason, BoundedText, Content, DiffSummary, ModelCallStatus, StopResult, ToolStatus,
    Usage,
};
use id_base::{BlockId, ItemId, ToolCallId};
use time_base::Timestamp;
use work_queue::{
    Actor, Attribution, Effects, EndedBy, FailureClass, FailureMessage, FinishOutcome, StateKind,
};

use crate::{
    ApprovalResolution, ApprovalResolved, BlockAborted, BlockCompleted, CommitBuilder, IdSource,
    ModelCallCompleted, PlannedCommit, Session, SpoolOwner, SpooledOutput, StopApplied,
    ToolCallCompleted, ToolPhase, TurnEnd, TurnFinished, convert::queue_error, failure::violated,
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
    /// Active time, excluding approval waits.
    pub active_ms: u64,
    /// Wall time.
    pub wall_ms: u64,
    /// Files changed in the project folder.
    pub changes: Option<DiffSummary>,
    /// When.
    pub at: Timestamp,
}

/// How [`close_running`] ends whatever the turn left open.
pub(super) struct Closing<'a> {
    pub(super) blocks: &'a [OpenBlockEnd],
    pub(super) abort: BlockAbortReason,
    pub(super) tool: ToolStatus,
    pub(super) approval: ApprovalResolution,
    pub(super) model: ModelCallStatus,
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
    if let Some(approval_id) = running.pending_approval() {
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
    let mut open: Vec<(u32, u32, ToolCallId, bool)> = running
        .tools()
        .iter()
        .filter(|(_, tool)| tool.phase != ToolPhase::Completed)
        .map(|(id, tool)| (tool.round, tool.ordinal, *id, tool.attempt.is_some()))
        .collect();
    open.sort_unstable();
    for (_, _, tool_call_id, started) in open {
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
                status: closing.tool,
                exit_code: None,
                summary: BoundedText::default(),
                output: spool.map(|spool| spool.output.clone()),
                output_preview: spool
                    .map_or_else(BoundedText::default, |spool| spool.preview.clone()),
                output_truncated: spool.is_some(),
                diff: None,
                duration_ms: None,
                // A started call may have had effects before it was cut off.
                partial_effects: if started {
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
            active_ms,
            wall_ms,
            changes,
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
                    message: message
                        .as_ref()
                        .map(|message| BoundedText::truncated(message.as_str())),
                    detail,
                },
                StopResult::FailedFirst,
                false,
                FinishOutcome::Failed { class, message },
            ),
            CompletionPath::Stopped { drain_timeout } => {
                let origin = stop.ok_or_else(missing_stop)?;
                (
                    TurnEnd::Stopped {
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
        let mut builder = self.begin(at);
        close_running(
            &mut builder,
            &Closing {
                blocks: &open_blocks,
                abort: if stopping {
                    BlockAbortReason::StoppedEmpty
                } else {
                    BlockAbortReason::ProviderError
                },
                tool: ToolStatus::Cancelled,
                approval: if stopping {
                    ApprovalResolution::CancelledByStop
                } else {
                    ApprovalResolution::Interrupted
                },
                model: ModelCallStatus::Cancelled,
                spools: &[],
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
