//! Claim, steer delivery and completion.
use crate::prelude::*;

use id_base::{ItemId, TurnId};

use crate::{ControlPayload, EndedBy, FailureClass, FailureMessage, Title, lane_head};

use super::{QueueChangeKind, control_row};

/// How a running item finished. Interruption is only planned by recovery.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FinishOutcome {
    /// Finished normally.
    Succeeded,
    /// Finished with a failure.
    Failed {
        /// The failure class.
        class: FailureClass,
        /// A safe human message.
        message: Option<FailureMessage>,
    },
    /// Drained after a Stop.
    Stopped {
        /// Who stopped it.
        by: EndedBy,
    },
}

impl From<FinishOutcome> for Transition {
    fn from(outcome: FinishOutcome) -> Self {
        match outcome {
            FinishOutcome::Succeeded => Self::Succeed,
            FinishOutcome::Failed { class, message } => Self::Fail { class, message },
            FinishOutcome::Stopped { by } => Self::Stop { by },
        }
    }
}

impl WorkQueue {
    /// Plans `Queued -> Running`, the head of a free lane only.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::ItemNotFound`] for an unknown item and
    /// [`ErrorKind::NotLaneHead`] when the item is not the head of a free lane.
    pub fn claim(&self, id: ItemId, by: Attribution) -> Result<QueueMutation, Error> {
        let item = self.claimable(id)?;
        let claimed = item.transitioned(&Transition::Claim, by.at)?;
        Ok(QueueMutation::new(claimed, QueueChangeKind::Claimed, by))
    }

    /// Plans a claim and its completion for one transaction.
    ///
    /// For instant items and pre-effect failures (S3-3 §3.5), which pass
    /// through Running without a commit in between.
    ///
    /// # Errors
    ///
    /// Returns the [`WorkQueue::claim`] errors, and
    /// [`ErrorKind::InvalidTransition`] for [`FinishOutcome::Stopped`].
    pub fn claim_and_finish(
        &self,
        id: ItemId,
        outcome: FinishOutcome,
        by: Attribution,
    ) -> Result<Vec<QueueMutation>, Error> {
        let claim = self.claim(id, by)?;
        let finished = claim.item().transitioned(&outcome.into(), by.at)?;
        let mut mutations = vec![
            claim,
            QueueMutation::new(finished.clone(), QueueChangeKind::Finished, by),
        ];
        mutations.extend(self.steer_reverts(&finished, by)?);
        Ok(mutations)
    }

    /// Plans completion of an executing item.
    ///
    /// Finishing a turn-lane item also reverts undelivered steer items to
    /// normal turns at their existing positions (S3-1 §2.4 rule 6).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::ItemNotFound`] for an unknown item and
    /// [`ErrorKind::InvalidTransition`] when the state does not allow `outcome`.
    pub fn finish(
        &self,
        id: ItemId,
        outcome: FinishOutcome,
        by: Attribution,
    ) -> Result<Vec<QueueMutation>, Error> {
        let item = self.live(id)?;
        let finished = item.transitioned(&outcome.into(), by.at)?;
        let mut mutations = vec![QueueMutation::new(
            finished.clone(),
            QueueChangeKind::Finished,
            by,
        )];
        mutations.extend(self.steer_reverts(&finished, by)?);
        Ok(mutations)
    }

    /// Returns the steer items pending delivery, in lane order.
    ///
    /// Empty unless a turn-lane item is Running: a Stopping turn has no boundary left.
    pub fn pending_steer(&self) -> Vec<&WorkItem> {
        let lane = self.lane_items(&Lane::Turn);
        if !lane.iter().any(|item| item.state() == &ItemState::Running) {
            return Vec::new();
        }
        lane.into_iter()
            .filter(|item| item.is_queued_steer())
            .collect()
    }

    /// Plans delivery of every pending steer item to `turn`, for a tool-round boundary.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidValue`] if a revision is exhausted.
    pub fn deliver_steer(
        &self,
        turn: TurnId,
        by: Attribution,
    ) -> Result<Vec<QueueMutation>, Error> {
        self.pending_steer()
            .into_iter()
            .map(|item| {
                let delivered = item.transitioned(&Transition::Deliver { turn }, by.at)?;
                Ok(QueueMutation::new(
                    delivered,
                    QueueChangeKind::Delivered,
                    by,
                ))
            })
            .collect()
    }

    /// Plans the durable audit record of a rename.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidItem`] only if the record's invariants break.
    pub fn record_set_title(
        &self,
        id: ItemId,
        title: Title,
        by: Attribution,
    ) -> Result<QueueMutation, Error> {
        control_row(
            id,
            ItemPayload::Control(ControlPayload::SetTitle(title)),
            by,
        )
    }

    /// Plans the steer reverts due when `finished` frees the turn lane.
    pub(crate) fn steer_reverts(
        &self,
        finished: &WorkItem,
        by: Attribution,
    ) -> Result<Vec<QueueMutation>, Error> {
        if finished.lane() != &Lane::Turn {
            return Ok(Vec::new());
        }
        self.lane_items(&Lane::Turn)
            .into_iter()
            .filter(|item| item.id() != finished.id() && item.is_queued_steer())
            .map(|item| {
                Ok(QueueMutation::new(
                    item.reverted_to_turn()?,
                    QueueChangeKind::RevertedToTurn,
                    by,
                ))
            })
            .collect()
    }

    pub(crate) fn live(&self, id: ItemId) -> Result<&WorkItem, Error> {
        self.items
            .get(&id)
            .ok_or_else(|| work_queue_err!(ItemNotFound { item: id }, "no such live queue item"))
    }

    fn claimable(&self, id: ItemId) -> Result<&WorkItem, Error> {
        let item = self.live(id)?;
        let head = lane_head(self.items.values(), item.lane());
        let lane_free = !self
            .lane_items(item.lane())
            .iter()
            .any(|other| other.state().is_executing());
        if lane_free && head.is_some_and(|head| head.id() == id) {
            return Ok(item);
        }
        Err(work_queue_err!(
            NotLaneHead { item: id },
            "only the head of a free lane can be claimed"
        ))
    }
}
