//! Turn completion: the engine's outcome, a drain timeout, or an interruption.
use crate::prelude::*;

use std::time::Duration;

use folder::Changes;
use observe_base::tracing::warn;
use session::{
    Completion, CompletionPath, OpenBlockEnd, RecoveryInput,
    re_exports::{
        AttemptId, BoundedText, ExecutionAttempt, InterruptReason, ItemId, RecoveryReason, TurnId,
    },
};
use tokio::time::Instant;
use turn_engine::{Outcome, PartialBlock, TurnReport};
use work_queue::{AttemptAction, AttemptState, FailureClass, FailureMessage};

use super::{ChildReport, SessionActor, TurnChild};

use crate::actor::{millis, now};

mod changes;

impl SessionActor {
    /// The child returned: join it and commit its outcome.
    pub(in crate::actor) async fn on_turn_report(
        &mut self,
        report: Option<ChildReport>,
    ) -> Result<(), Error> {
        let Some(mut child) = self.turn.take() else {
            return Ok(());
        };
        let deadline = Instant::now() + self.config.parts().stop_drain_deadline;
        // The report is sent last, so the task is ending; a panic surfaces as no report.
        let joined = child.owner.shutdown(deadline.into_std()).await;
        let path = match report {
            Some(report) if joined.is_clean() => self.ended_of(&child, report),
            _ => Ended::failed(
                FailureClass::Internal,
                "turn task ended without a report",
                &child,
            ),
        };
        self.complete(&child, path).await
    }

    /// The drain deadline expired: abort and join the child, record `cleanup: incomplete`.
    pub(in crate::actor) async fn on_drain_timeout(&mut self) -> Result<(), Error> {
        let Some(mut child) = self.turn.take() else {
            return Ok(());
        };
        let _report = child.owner.shutdown(Instant::now().into_std()).await;
        let path = Ended {
            path: CompletionPath::Stopped {
                drain_timeout: true,
            },
            partial: Vec::new(),
            active: child.started.elapsed(),
            wall: child.started.elapsed(),
            changes: None,
        };
        self.complete(&child, path).await
    }

    /// Records what still runs as `interrupted{shutdown}`, as recovery would, with the
    /// running call's spool attached.
    pub(in crate::actor) async fn interrupt(&mut self) -> Result<(), Error> {
        let mut attempts: Vec<ExecutionAttempt> = Vec::new();
        if let Some(running) = self.session.state().running() {
            let item = running.item_id();
            attempts.extend(
                running
                    .tools()
                    .iter()
                    .filter_map(|(call, tool)| tool.attempt.map(|id| started(id, item, *call))),
            );
        }
        if let Some(job) = self.job.as_ref() {
            attempts.push(job.attempt());
        }
        let executing = self
            .session
            .queue()
            .items()
            .any(|item| item.state().is_executing());
        if !executing {
            return Ok(());
        }
        let calls = self.open_spool_owners();
        let spools = self.spooled_outputs(&calls).await;
        let input = RecoveryInput {
            reason: InterruptReason::Shutdown,
            recovery_reason: RecoveryReason::UncleanShutdown,
            prior_fence: self.lease.fence().get(),
            attempts,
            spools,
            at: now()?,
        };
        let planned = self
            .session
            .recover(&input, &mut self.ids)
            .map_err(|source| Error::session(source, "interruption planning failed"))?;
        self.commit(planned).await?;
        self.clear_approvals();
        self.live.clear(None);
        self.block_spools.clear();
        self.discard_spools(&[]).await;
        Ok(())
    }

    /// How a child's report ends its turn.
    pub(in crate::actor) fn ended_of(&self, child: &TurnChild, report: ChildReport) -> Ended {
        Ended {
            changes: report.changes,
            ..self.path_of(child, report.turn)
        }
    }

    fn path_of(&self, child: &TurnChild, report: TurnReport) -> Ended {
        let (path, partial) = match report.outcome {
            Outcome::Completed { .. } => (CompletionPath::Completed, Vec::new()),
            Outcome::CutOff { cut } => (CompletionPath::CutOff { cut }, Vec::new()),
            Outcome::Stopped {
                partial,
                drain_timed_out,
            } if child.stop.is_some() => (
                CompletionPath::Stopped {
                    drain_timeout: drain_timed_out,
                },
                partial,
            ),
            Outcome::Stopped { partial, .. } => (
                CompletionPath::Failed {
                    class: FailureClass::Internal,
                    message: Some(FailureMessage::truncated("turn stopped without a stop")),
                    detail: None,
                },
                partial,
            ),
            Outcome::Failed { failure, partial } => {
                let detail = failure.detail.as_ref().map(agent::ProviderDetail::as_str);
                warn!(
                    turn = %child.turn,
                    class = %failure.class,
                    message = failure.message.as_str(),
                    provider_detail = detail,
                    "turn failed"
                );
                (
                    CompletionPath::Failed {
                        class: failure.class,
                        message: Some(failure.message),
                        detail: detail.map(BoundedText::truncated),
                    },
                    partial,
                )
            }
        };
        Ended {
            path,
            partial,
            active: report.active,
            wall: report.wall,
            changes: None,
        }
    }

    /// Commits the completion: open blocks, `TurnFinished`, `StopApplied`, item terminal.
    pub(in crate::actor) async fn complete(
        &mut self,
        child: &TurnChild,
        ended: Ended,
    ) -> Result<(), Error> {
        let mut open_blocks = Vec::new();
        let partial = if ended.partial.is_empty() {
            self.buffered_partial(child.turn).await
        } else {
            ended.partial
        };
        for block in partial {
            // Partial output is best effort: a blob write failure must not prevent the
            // terminal completion from recording the turn's intentional partial state.
            let Ok(content) = self.place_block(block.text).await else {
                continue;
            };
            open_blocks.push(OpenBlockEnd {
                block: block.block,
                content,
            });
        }
        let changes = match ended.changes {
            Some(changes) => self.diff_summary(changes).await,
            None => None,
        };
        let calls = self.open_tool_calls();
        let spools = self.spooled_outputs(&calls).await;
        let completion = Completion {
            item: child.item,
            path: ended.path,
            stop: child.stop,
            open_blocks,
            spools,
            active_ms: millis(ended.active),
            wall_ms: millis(ended.wall),
            changes,
            cleanup_incomplete: self.has_turn_operations(),
            at: now()?,
        };
        let planned = self
            .session
            .complete_turn(completion, &mut self.ids)
            .map_err(|source| Error::session(source, "completion planning failed"))?;
        self.commit(planned).await?;
        self.clear_approvals();
        let keep = self.job_key();
        self.live.clear(keep);
        self.block_spools.clear();
        self.discard_spools(keep.as_slice()).await;
        self.release_idle();
        if self.accepting {
            self.auto_title(child.turn).await?;
        }
        Ok(())
    }

    /// The buffered text of the running turn's open blocks, for an aborted child.
    async fn buffered_partial(&self, turn: TurnId) -> Vec<PartialBlock> {
        let blocks: Vec<_> = self
            .session
            .state()
            .running()
            .filter(|running| running.turn_id() == turn)
            .map(|running| running.open_blocks().iter().copied().collect::<Vec<_>>())
            .unwrap_or_default();
        let mut partial = Vec::new();
        for block in blocks {
            if let Some(text) = self.block_text(block).await {
                partial.push(PartialBlock { block, text });
            }
        }
        partial
    }
}

/// How a child ended, before placement.
pub(in crate::actor) struct Ended {
    path: CompletionPath,
    partial: Vec<PartialBlock>,
    active: Duration,
    wall: Duration,
    changes: Option<Changes>,
}

impl Ended {
    fn failed(class: FailureClass, message: &str, child: &TurnChild) -> Self {
        Self {
            path: CompletionPath::Failed {
                class,
                message: Some(FailureMessage::truncated(message)),
                detail: None,
            },
            partial: Vec::new(),
            active: child.started.elapsed(),
            wall: child.started.elapsed(),
            changes: None,
        }
    }
}

fn started(id: AttemptId, item: ItemId, call: session::re_exports::ToolCallId) -> ExecutionAttempt {
    ExecutionAttempt {
        id,
        item,
        action: AttemptAction::Tool(call),
        state: AttemptState::Started,
    }
}
