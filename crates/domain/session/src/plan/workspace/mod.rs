//! Workspace item claim and finish (S3-3 §3.5).
use crate::prelude::*;

use event_records::{BoundedText, StopResult, WorkspaceAction};
use id_base::{AttemptId, ItemId};
use time_base::Timestamp;
use work_queue::{
    Actor, Attribution, EndedBy, FinishOutcome, ItemPayload, StateKind, WorkspacePayload,
};

use crate::{
    IdSource, PlannedCommit, Session, StopApplied, StopOrigin, WorkspaceActionEnd,
    WorkspaceActionFinished, WorkspaceActionStarted, convert::queue_error,
};

/// A workspace action's end, and the Stop that reached it, if any.
#[derive(Clone, Debug)]
pub struct WorkspaceEnd {
    /// The final event. `Interrupted` is planned by recovery alone.
    pub event: WorkspaceActionFinished,
    /// The Stop, required while the item is Stopping.
    pub stop: Option<StopOrigin>,
}

impl Session {
    /// Plans a claim: the item to Running, `WorkspaceActionStarted` and its attempt row.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] for an unknown item, [`ErrorKind::InvalidValue`] for an item
    /// outside the workspace lane, and the errors of the queue, builder and `ids`.
    pub fn claim_workspace_action(
        &self,
        item: ItemId,
        attempt_id: AttemptId,
        summary: BoundedText<2048>,
        at: Timestamp,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let row = self.live_item(item)?;
        let ItemPayload::Workspace(payload) = row.payload() else {
            return Err(session_err!(
                InvalidValue { field: "item_kind" },
                "this item is not a workspace action"
            ));
        };
        let action = match payload {
            WorkspacePayload::Execute(_) => WorkspaceAction::Execute,
            WorkspacePayload::Commit { .. } => WorkspaceAction::Commit,
            WorkspacePayload::Apply { .. } => WorkspaceAction::Apply,
        };
        let by = Attribution {
            by: Actor::Master,
            at,
        };
        let mut builder = self.begin(at);
        builder.event(
            ids.event_id()?,
            row.submitted().by,
            WorkspaceActionStarted {
                item_id: item,
                action,
                attempt_id,
                summary,
            },
        )?;
        builder.queue(self.queue.claim(item, by).map_err(queue_error)?);
        builder.finish()
    }

    /// Plans the finish: `WorkspaceActionFinished`, `StopApplied` after a Stop, and the
    /// item's terminal state, closing its attempt.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidValue`] for an interrupted end or a Stopping item without its
    /// Stop, and the errors of the queue, builder and `ids`.
    pub fn finish_workspace_action(
        &self,
        end: WorkspaceEnd,
        at: Timestamp,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let WorkspaceEnd { event, stop } = end;
        let item = event.item_id;
        let stopping = self.live_item(item)?.state().kind() == StateKind::Stopping;
        let stop = stop.filter(|_| stopping);
        let invalid = || {
            session_err!(
                InvalidValue { field: "stop" },
                "this end does not fit the item's state"
            )
        };
        if stopping && stop.is_none() {
            return Err(invalid());
        }
        let (outcome, result) = match event.end {
            WorkspaceActionEnd::Succeeded => (FinishOutcome::Succeeded, StopResult::CompletedFirst),
            WorkspaceActionEnd::Failed { class } => (
                FinishOutcome::Failed {
                    class,
                    message: None,
                },
                StopResult::FailedFirst,
            ),
            WorkspaceActionEnd::Stopped => {
                let origin = stop.ok_or_else(invalid)?;
                (
                    FinishOutcome::Stopped {
                        by: EndedBy {
                            actor: origin.by,
                            stop_item: Some(origin.stop_item),
                        },
                    },
                    StopResult::Stopped,
                )
            }
            WorkspaceActionEnd::Interrupted { .. } => return Err(invalid()),
        };
        let mut builder = self.begin(at);
        builder.event(ids.event_id()?, Actor::Master, event)?;
        if let Some(origin) = stop {
            builder.event(
                ids.event_id()?,
                Actor::Master,
                StopApplied {
                    stop_item_id: origin.stop_item,
                    item_id: item,
                    result,
                    cleanup_incomplete: false,
                },
            )?;
        }
        let by = Attribution {
            by: Actor::Master,
            at,
        };
        builder.queue_all(self.queue.finish(item, outcome, by).map_err(queue_error)?);
        builder.finish()
    }
}
