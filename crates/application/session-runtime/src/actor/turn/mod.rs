//! Turn-lane scheduling: admission, claim, the turn child, completion.
use crate::prelude::*;

use std::{num::NonZeroUsize, sync::Arc};

use runtime_base::TaskOwner;
use session::{
    MessageSource, ResolvedMessage, StopOrigin, TurnClaim,
    re_exports::{ItemId, TurnId},
};
use tokio::{sync::oneshot, time::Instant};
use turn_engine::TurnReport;
use work_queue::{
    Actor, Attribution, FailureClass, FailureMessage, FinishOutcome, ItemPayload, Lane, LaneLimits,
    ResourceCapacity, ResourceRequest, ResourceTable, TurnPayload, WorkItem,
};

use crate::{ResolvedModel, ResourcePermit};

use super::{SessionActor, now};

pub(super) use resolve::message_digests;

mod child;
mod complete;
mod resolve;

type Admitted = Result<(ResourcePermit, Option<ResolvedModel>), Error>;

/// A turn item waiting for `session-active` and its model, in an owned task.
/// Dropping it aborts the wait.
pub(super) struct Admission {
    item: ItemId,
    _owner: TaskOwner,
    result: oneshot::Receiver<Admitted>,
}

/// The running turn's child task and what its completion needs.
pub(super) struct TurnChild {
    pub(super) item: ItemId,
    pub(super) turn: TurnId,
    pub(super) owner: TaskOwner,
    report: Option<oneshot::Receiver<TurnReport>>,
    started: Instant,
    pub(super) drain_deadline: Option<Instant>,
    pub(super) stop: Option<StopOrigin>,
    // Held while the turn runs; dropping it releases `session-active`.
    _permit: ResourcePermit,
}

/// Resolves with the child's report; `None` when it ended without one.
pub(super) async fn report(child: Option<&mut TurnChild>) -> Option<TurnReport> {
    match child.and_then(|child| child.report.as_mut()) {
        Some(receiver) => receiver.await.ok(),
        None => std::future::pending().await,
    }
}

/// Resolves with the pending admission's result.
pub(super) async fn admitted(admission: Option<&mut Admission>) -> Admitted {
    match admission {
        Some(admission) => (&mut admission.result)
            .await
            .map_err(|_dropped| session_runtime_err!(Internal, "admission task ended"))?,
        None => std::future::pending().await,
    }
}

impl SessionActor {
    /// Starts the turn lane's head when nothing runs: instant items apply at once,
    /// turns wait for admission.
    pub(super) async fn schedule(&mut self) -> Result<(), Error> {
        while self.accepting && self.turn.is_none() && self.admission.is_none() {
            let Some(head) = self.runnable_turn() else {
                return Ok(());
            };
            match head.payload() {
                ItemPayload::Turn(
                    TurnPayload::SetPolicy(_) | TurnPayload::SetActiveBranch { .. },
                ) => {
                    self.apply_instant(&head).await?;
                }
                _ => self.admit(&head)?,
            }
        }
        Ok(())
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
            _ => self
                .session
                .apply_set_active_branch(item.id(), at, &mut self.ids),
        };
        match planned {
            Ok(planned) => self.commit(planned).await.map(drop),
            Err(error) if error.kind() == session::ErrorKind::Entropy => {
                Err(Error::session(error, "id minting failed"))
            }
            // The change no longer applies: the item fails, the lane moves on.
            Err(_) => {
                self.fail_unclaimed(item.id(), "the change no longer applies")
                    .await
            }
        }
    }

    /// Fails a queued item that cannot start, without a turn.
    async fn fail_unclaimed(&mut self, item: ItemId, message: &str) -> Result<(), Error> {
        let at = now()?;
        let outcome = FinishOutcome::Failed {
            class: FailureClass::Internal,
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
        let (sender, result) = oneshot::channel();
        let mut owner = TaskOwner::with_parent("session-admission", NonZeroUsize::MIN, &self.token);
        owner
            .spawn("admission", move |_cancel| async move {
                let admitted = async {
                    let permit = resources.acquire(ResourceRequest::session_active()).await?;
                    let model = tokio::time::timeout(deadline, models.resolve(profile))
                        .await
                        .map_err(|_elapsed| Error::timeout())??;
                    Ok((permit, model))
                }
                .await;
                // A dropped receiver means the actor gave up; the permit is released here.
                let _gone = sender.send(admitted);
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

    /// Claims the admitted item in one transaction and starts its child.
    pub(super) async fn on_admitted(
        &mut self,
        admitted: Result<(ResourcePermit, Option<ResolvedModel>), Error>,
    ) -> Result<(), Error> {
        let Some(admission) = self.admission.take() else {
            return Ok(());
        };
        // A master port failure stops the actor; the supervisor restarts it with backoff.
        let (permit, model) = admitted?;
        let Some(row) = self.session.queue().item(admission.item).cloned() else {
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
            Err(_) => {
                return self
                    .fail_unclaimed(row.id(), "the turn to replace is gone")
                    .await;
            }
        };
        self.commit(planned).await?;
        match (model, self.session.state().running().cloned()) {
            (Some(model), Some(running)) if running.item_id() == row.id() => {
                self.spawn_turn(&running, model, permit)
            }
            // Failed `no_profile` inside the claim; the permit is released here.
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
