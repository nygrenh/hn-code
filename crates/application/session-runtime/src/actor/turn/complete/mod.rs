//! Turn completion: the engine's outcome, a drain timeout, or an interruption.
use crate::prelude::*;

use std::time::Duration;

use session::{
    Completion, CompletionPath, OpenBlockEnd, RecoveryInput, ToolPhase,
    re_exports::{AttemptId, ExecutionAttempt, InterruptReason, ItemId, RecoveryReason, TurnId},
};
use tokio::time::Instant;
use turn_engine::{Outcome, PartialBlock, TurnReport};
use work_queue::{AttemptAction, AttemptState, FailureClass, FailureMessage};

use super::{SessionActor, TurnChild};
use crate::actor::now;

impl SessionActor {
    /// The child returned: join it and commit its outcome.
    pub(in crate::actor) async fn on_turn_report(
        &mut self,
        report: Option<TurnReport>,
    ) -> Result<(), Error> {
        let Some(mut child) = self.turn.take() else {
            return Ok(());
        };
        let deadline = Instant::now() + self.config.parts().stop_drain_deadline;
        // The report is sent last, so the task is ending; a panic surfaces as no report.
        let _joined = child.owner.shutdown(deadline.into_std()).await;
        let path = match report {
            Some(report) => self.path_of(&child, report),
            None => Ended::failed(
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
        };
        self.complete(&child, path).await
    }

    /// Records a running turn as `interrupted{shutdown}`, as recovery would.
    pub(in crate::actor) async fn interrupt(&mut self) -> Result<(), Error> {
        let Some(running) = self.session.state().running() else {
            return Ok(());
        };
        let item = running.item_id();
        let attempts = running
            .tools()
            .iter()
            .filter(|(_, tool)| tool.phase != ToolPhase::Completed)
            .filter_map(|(call, tool)| tool.attempt.map(|id| started(id, item, *call)))
            .collect();
        let input = RecoveryInput {
            reason: InterruptReason::Shutdown,
            recovery_reason: RecoveryReason::UncleanShutdown,
            prior_fence: self.lease.fence().get(),
            attempts,
            spools: Vec::new(),
            at: now()?,
        };
        let planned = self
            .session
            .recover(&input, &mut self.ids)
            .map_err(|source| Error::session(source, "interruption planning failed"))?;
        self.commit(planned).await?;
        self.live.clear();
        Ok(())
    }

    pub(in crate::actor) fn path_of(&self, child: &TurnChild, report: TurnReport) -> Ended {
        let (path, partial) = match report.outcome {
            Outcome::Completed { .. } => (CompletionPath::Completed, Vec::new()),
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
                },
                partial,
            ),
            Outcome::Failed { failure, partial } => (
                CompletionPath::Failed {
                    class: failure.class,
                    message: Some(failure.message),
                },
                partial,
            ),
        };
        Ended {
            path,
            partial,
            active: report.active,
            wall: report.wall,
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
            self.buffered_partial(child.turn)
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
        let completion = Completion {
            item: child.item,
            path: ended.path,
            stop: child.stop,
            open_blocks,
            active_ms: millis(ended.active),
            wall_ms: millis(ended.wall),
            at: now()?,
        };
        let planned = self
            .session
            .complete_turn(completion, &mut self.ids)
            .map_err(|source| Error::session(source, "completion planning failed"))?;
        self.commit(planned).await?;
        self.live.clear();
        Ok(())
    }

    /// The buffered text of the running turn's open blocks, for an aborted child.
    fn buffered_partial(&self, turn: TurnId) -> Vec<PartialBlock> {
        self.session
            .state()
            .running()
            .filter(|running| running.turn_id() == turn)
            .map(|running| {
                running
                    .open_blocks()
                    .iter()
                    .filter_map(|block| {
                        self.live.full_text(*block).map(|text| PartialBlock {
                            block: *block,
                            text,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// How a child ended, before placement.
pub(in crate::actor) struct Ended {
    path: CompletionPath,
    partial: Vec<PartialBlock>,
    active: Duration,
    wall: Duration,
}

impl Ended {
    fn failed(class: FailureClass, message: &str, child: &TurnChild) -> Self {
        Self {
            path: CompletionPath::Failed {
                class,
                message: Some(FailureMessage::truncated(message)),
            },
            partial: Vec::new(),
            active: child.started.elapsed(),
            wall: child.started.elapsed(),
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

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
