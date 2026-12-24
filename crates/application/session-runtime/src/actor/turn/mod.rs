//! Turn-lane scheduling: admission, claim, the turn child, completion.
use crate::prelude::*;

use std::{num::NonZeroUsize, sync::Arc};

use folder::Changes;
use runtime_base::TaskOwner;
use session::{
    ConflictCurrent, MessageSource, ResolvedMessage, StopOrigin, TurnClaim, ValidationRule,
    re_exports::{ItemId, TurnId},
};
use tokio::{sync::oneshot, time::Instant};
use turn_engine::TurnReport;
use work_queue::{
    Actor, Attribution, FailureClass, FailureMessage, FinishOutcome, ItemPayload, Lane, LaneLimits,
    ResourceCapacity, ResourceRequest, ResourceTable, TurnPayload, WorkItem,
};

use crate::{ResolvedModel, ResourcePermit, project_folder::FolderGuard};

use super::{SessionActor, now, summary::SummaryStart};

pub(super) use resolve::message_digests;

mod child;
mod complete;
mod resolve;

/// What an admission task got.
pub(super) enum Admitted {
    /// `session-active` when it was not held, and the turn's model.
    Turn(Result<(Option<ResourcePermit>, Option<ResolvedModel>), Error>),
    /// The exclusive folder lock, and `session-active` when it was not held.
    Workspace(Result<(FolderGuard, Option<ResourcePermit>), Error>),
    /// `session-active` when it was not held, and what a summary can cover.
    Summary(Result<(Option<ResourcePermit>, SummaryStart), Error>),
    /// `session-active` when it was not held.
    Background(Result<Option<ResourcePermit>, Error>),
}

/// A head item waiting for its admission resources in an owned task.
/// Dropping it aborts the wait. One admission runs at a time.
pub(super) struct Admission {
    pub(super) item: ItemId,
    pub(super) _owner: TaskOwner,
    pub(super) result: oneshot::Receiver<Admitted>,
}

/// The running turn's child task and what its completion needs.
pub(super) struct TurnChild {
    pub(super) item: ItemId,
    pub(super) turn: TurnId,
    pub(super) owner: TaskOwner,
    pub(super) model: ResolvedModel,
    report: Option<oneshot::Receiver<ChildReport>>,
    started: Instant,
    pub(super) drain_deadline: Option<Instant>,
    pub(super) stop: Option<StopOrigin>,
}

/// What the turn's child returns.
pub(super) struct ChildReport {
    pub(super) turn: TurnReport,
    /// Files of the folder that differ from before the turn's first write.
    pub(super) changes: Option<Changes>,
}

/// Resolves with the child's report; `None` when it ended without one.
pub(super) async fn report(child: Option<&mut TurnChild>) -> Option<ChildReport> {
    match child.and_then(|child| child.report.as_mut()) {
        Some(receiver) => receiver.await.ok(),
        None => std::future::pending().await,
    }
}

/// Resolves with the pending admission's result.
pub(super) async fn admitted(admission: Option<&mut Admission>) -> Result<Admitted, Error> {
    match admission {
        Some(admission) => (&mut admission.result)
            .await
            .map_err(|_dropped| session_runtime_err!(Internal, "admission task ended")),
        None => std::future::pending().await,
    }
}

impl SessionActor {
    /// Starts lane heads: the turn lane first (instant items apply at once, turns wait
    /// for admission), then the workspace lane, then the background lane.
    pub(super) async fn schedule(&mut self) -> Result<(), Error> {
        if self.physical_admission_fenced() {
            return Ok(());
        }
        while self.accepting && self.admission.is_none() {
            let turn_lane_idle = self.turn.is_none() && self.summary.is_none();
            if let Some(head) = turn_lane_idle.then(|| self.runnable_turn()).flatten() {
                match head.payload() {
                    ItemPayload::Turn(
                        TurnPayload::SetPolicy(_)
                        | TurnPayload::SetActiveBranch { .. }
                        | TurnPayload::SelectContextRoot(_),
                    ) => self.apply_instant(&head).await?,
                    ItemPayload::Turn(TurnPayload::Summarise { focus }) => {
                        self.admit_summary(&head, focus.clone())?;
                    }
                    _ => self.admit(&head)?,
                }
                continue;
            }
            if let Some(head) = self.job.is_none().then(|| self.workspace_head()).flatten() {
                self.admit_workspace(&head)?;
                continue;
            }
            match self
                .background
                .is_none()
                .then(|| self.background_head())
                .flatten()
            {
                Some(head) => self.admit_background(&head)?,
                None => return Ok(()),
            }
        }
        Ok(())
    }

    fn physical_admission_fenced(&self) -> bool {
        self.ports.operations.has_unresolved()
            || (self.turn.is_none() && self.has_turn_operations())
    }

    /// Whether physical work other than the workspace job's has yet to end.
    pub(super) fn has_turn_operations(&self) -> bool {
        self.ports
            .operations
            .has_other_than(self.job_key().map(crate::SpoolKey::as_tool_call))
    }

    /// The scheduler's grant in the turn lane, against this session's own resources.
    fn runnable_turn(&self) -> Option<WorkItem> {
        let table = ResourceTable::new(ResourceCapacity {
            max_processes: 1,
            max_model_per_profile: 1,
            session_active: 1,
        });
        let queue = self.session.queue();
        let schedule = queue.select_runnable(&[], &table, &LaneLimits::default());
        schedule
            .runnable_items()
            .filter_map(|item| queue.item(item))
            .find(|item| item.lane() == &Lane::Turn)
            .cloned()
    }

    async fn apply_instant(&mut self, item: &WorkItem) -> Result<(), Error> {
        let at = now()?;
        let planned = match item.payload() {
            ItemPayload::Turn(TurnPayload::SetPolicy(_)) => {
                self.session.apply_set_policy(item.id(), at, &mut self.ids)
            }
            ItemPayload::Turn(TurnPayload::SelectContextRoot(_)) => self
                .session
                .apply_select_context_root(item.id(), at, &mut self.ids),
            _ => self
                .session
                .apply_set_active_branch(item.id(), at, &mut self.ids),
        };
        match planned {
            Ok(planned) => self.commit(planned).await.map(drop),
            Err(error) if error.kind() == session::ErrorKind::Entropy => {
                Err(Error::session(error, "id minting failed"))
            }
            // The change no longer applies: the item fails `rejected`, the lane moves on.
            Err(error) => {
                self.fail_unclaimed(item.id(), rejection(error.kind()))
                    .await
            }
        }
    }

    /// Fails a queued item whose target is gone, without a turn: `rejected`.
    async fn fail_unclaimed(&mut self, item: ItemId, message: &str) -> Result<(), Error> {
        self.fail_queued(item, FailureClass::Rejected, message)
            .await
    }

    /// Fails a queued item with `class`, without claiming it.
    pub(super) async fn fail_queued(
        &mut self,
        item: ItemId,
        class: FailureClass,
        message: &str,
    ) -> Result<(), Error> {
        let at = now()?;
        let outcome = FinishOutcome::Failed {
            class,
            message: Some(FailureMessage::truncated(message)),
        };
        let by = Attribution {
            by: Actor::Master,
            at,
        };
        let mutations = self
            .session
            .queue()
            .claim_and_finish(item, outcome, by)
            .map_err(Error::queue)?;
        let mut builder = self.session.begin(at);
        builder.queue_all(mutations);
        let planned = builder
            .finish()
            .map_err(|source| Error::session(source, "item failure planning failed"))?;
        self.commit(planned).await.map(drop)
    }

    /// Waits for `session-active` and the turn's model off the loop.
    fn admit(&mut self, item: &WorkItem) -> Result<(), Error> {
        let resources = Arc::clone(&self.ports.resources);
        let models = Arc::clone(&self.ports.models);
        let profile = item
            .overrides()
            .profile
            .or_else(|| self.session.state().policy().default_profile());
        let deadline = self.config.parts().store_op_deadline;
        let need_active = self.active.is_none();
        let (sender, result) = oneshot::channel();
        let mut owner = TaskOwner::with_parent("session-admission", NonZeroUsize::MIN, &self.token);
        owner
            .spawn("admission", move |_cancel| async move {
                let admitted = async {
                    let permit = match need_active {
                        true => Some(resources.acquire(ResourceRequest::session_active()).await?),
                        false => None,
                    };
                    let model = tokio::time::timeout(deadline, models.resolve(profile))
                        .await
                        .map_err(|_elapsed| Error::timeout())??;
                    Ok((permit, model))
                }
                .await;
                // A dropped receiver means the actor gave up; the permit is released here.
                let _gone = sender.send(Admitted::Turn(admitted));
                Ok::<(), std::convert::Infallible>(())
            })
            .map_err(|source| {
                session_runtime_err!(Internal, "admission task not started", source)
            })?;
        self.admission = Some(Admission {
            item: item.id(),
            _owner: owner,
            result,
        });
        Ok(())
    }

    /// Starts the admitted item; a port failure stops the actor, which the supervisor
    /// restarts with backoff.
    pub(super) async fn on_admitted(
        &mut self,
        admitted: Result<Admitted, Error>,
    ) -> Result<(), Error> {
        let Some(admission) = self.admission.take() else {
            return Ok(());
        };
        if self.physical_admission_fenced() {
            self.release_idle();
            return Ok(());
        }
        let result = match admitted? {
            Admitted::Turn(turn) => self.on_turn_admitted(admission.item, turn).await,
            Admitted::Workspace(workspace) => {
                self.on_workspace_admitted(admission.item, workspace).await
            }
            Admitted::Summary(start) => self.on_summary_admitted(admission.item, start).await,
            Admitted::Background(permit) => {
                self.on_background_admitted(admission.item, permit).await
            }
        };
        self.release_idle();
        result
    }

    /// Claims the admitted turn in one transaction and starts its child.
    async fn on_turn_admitted(
        &mut self,
        item: ItemId,
        admitted: Result<(Option<ResourcePermit>, Option<ResolvedModel>), Error>,
    ) -> Result<(), Error> {
        let (permit, model) = admitted?;
        if self.active.is_none() {
            self.active = permit;
        }
        let Some(row) = self.session.queue().item(item).cloned() else {
            return Ok(());
        };
        let message = match self.session.message_source(&row) {
            Some(MessageSource::Payload(message)) => self.resolve_payload(message).await?,
            Some(MessageSource::OriginalOf(turn)) => {
                let record = self
                    .read(self.db.user_message(turn), "user message read failed")
                    .await?;
                record
                    .map(|record| ResolvedMessage::from_record(&record))
                    .transpose()
                    .map_err(|source| Error::session(source, "stored message is invalid"))?
            }
            Some(MessageSource::PlanNote(note)) => Some(
                ResolvedMessage::from_note(note)
                    .map_err(|source| Error::session(source, "plan note is invalid"))?,
            ),
            None => None,
        };
        let Some(message) = message else {
            return self
                .fail_unclaimed(row.id(), "the message to send is gone")
                .await;
        };
        let claim = TurnClaim {
            item: row.id(),
            model: model.as_ref().map(|model| model.choice.clone()),
            message,
            at: now()?,
        };
        let planned = match self.session.claim_turn(claim, &mut self.ids) {
            Ok(planned) => planned,
            Err(error) if error.kind() == session::ErrorKind::Entropy => {
                return Err(Error::session(error, "id minting failed"));
            }
            Err(error) => {
                let reason = match error.kind() {
                    session::ErrorKind::Conflict {
                        current: ConflictCurrent::Plan(_),
                        ..
                    } => "The conversation changed before the work started. Accept the plan again.",
                    _ => "the turn to replace is gone",
                };
                return self.fail_unclaimed(row.id(), reason).await;
            }
        };
        self.commit(planned).await?;
        match (model, self.session.state().running().cloned()) {
            (Some(model), Some(running)) if running.item_id() == row.id() => {
                self.spawn_turn(&running, model)
            }
            // Failed `no_profile` inside the claim.
            _ => Ok(()),
        }
    }

    /// Drops a pending admission for an item that is no longer queued.
    pub(super) fn cancel_admission(&mut self, item: ItemId) {
        if self
            .admission
            .as_ref()
            .is_some_and(|admission| admission.item == item)
        {
            self.admission = None;
            self.release_idle();
        }
    }

    /// Fires the running turn's cancellation and arms the drain deadline.
    pub(super) fn begin_drain(&mut self, stop: StopOrigin) {
        let drain = self.config.parts().stop_drain_deadline;
        if let Some(child) = self.turn.as_mut() {
            child.stop = Some(stop);
            if child.drain_deadline.is_none() {
                child.drain_deadline = Some(Instant::now() + drain);
            }
            child.owner.cancel();
        }
    }

    pub(super) fn new_owner(&self) -> TaskOwner {
        TaskOwner::with_parent("session-turn", NonZeroUsize::MIN, &self.token)
    }
}

/// Why a change to the conversation was not made.
fn rejection(kind: session::ErrorKind) -> &'static str {
    let session::ErrorKind::Validation { rule } = kind else {
        return "the change no longer applies";
    };
    match rule {
        ValidationRule::NotIdleLeaf => "the conversation went on since",
        ValidationRule::RootAlreadySelected => "the model already reads the conversation this way",
        ValidationRule::UnknownRoot | ValidationRule::RootOffBranch => {
            "that summary is not part of this conversation"
        }
        _ => "the change no longer applies",
    }
}
