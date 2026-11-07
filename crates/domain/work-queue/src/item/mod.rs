//! The work item and its invariants.
use crate::prelude::*;

use id_base::ItemId;
use time_base::Timestamp;

use crate::{ResourceRequest, state::illegal};

pub use values::{Delivery, ItemRevision, LanePosition, Mode, TurnOverrides};

mod values;

/// The fields of a [`WorkItem`], for storage adapters to restore one.
///
/// A passive record: `WorkItem::try_from` is the only way back to a checked
/// item, so any row that fails the invariants is rejected on read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkItemParts {
    /// The item id.
    pub id: ItemId,
    /// The lane.
    pub lane: Lane,
    /// The payload.
    pub payload: ItemPayload,
    /// The state.
    pub state: ItemState,
    /// The position in the lane.
    pub position: LanePosition,
    /// The delivery; stays `Steer` on a delivered item.
    pub delivery: Delivery,
    /// The per-turn overrides.
    pub overrides: TurnOverrides,
    /// The item this one retries.
    pub retry_of: Option<ItemId>,
    /// The revision.
    pub revision: ItemRevision,
    /// The declared admission resources.
    pub resources: ResourceSet,
    /// Who submitted it.
    pub submitted: Attribution,
    /// Who last edited it.
    pub edited: Option<Attribution>,
    /// When it was claimed.
    pub claimed_at: Option<Timestamp>,
    /// When a stop was requested.
    pub cancel_requested_at: Option<Timestamp>,
    /// When it reached a terminal state.
    pub finished_at: Option<Timestamp>,
}

/// A validated work item. Changes produce a new value.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkItem(WorkItemParts);

impl TryFrom<WorkItemParts> for WorkItem {
    type Error = Error;

    fn try_from(parts: WorkItemParts) -> Result<Self, Self::Error> {
        validate(&parts)?;
        Ok(Self(parts))
    }
}

impl From<WorkItem> for WorkItemParts {
    fn from(item: WorkItem) -> Self {
        item.0
    }
}

/// Mirrors the `work_items` CHECK constraints, plus what SQL cannot express.
fn validate(parts: &WorkItemParts) -> Result<(), Error> {
    let kind = parts.payload.kind();
    let terminal = parts.state.is_terminal();
    let control = parts.lane == Lane::Control;
    let state = parts.state.kind();
    let rules = [
        (parts.lane.kind() == kind.lane_kind(), "lane"),
        (!control || state == StateKind::Succeeded, "state"),
        (
            parts.delivery == Delivery::NextTurn || kind.allows_steer(),
            "delivery",
        ),
        (
            state != StateKind::Delivered || parts.delivery == Delivery::Steer,
            "delivery",
        ),
        (
            parts.overrides.is_empty() || kind.allows_overrides(),
            "overrides",
        ),
        (terminal == parts.finished_at.is_some(), "finished_at"),
        (
            state != StateKind::Stopping || parts.cancel_requested_at.is_some(),
            "cancel_requested_at",
        ),
        (
            !parts.state.is_executing() || parts.claimed_at.is_some(),
            "claimed_at",
        ),
        (declares_required_resources(parts, control), "resources"),
    ];
    match rules.iter().find(|(holds, _)| !holds) {
        Some((_, field)) => Err(work_queue_err!(
            InvalidItem { field },
            format!("invalid work item {field}")
        )),
        None => Ok(()),
    }
}

/// Everything queued holds `session-active`, workspace items hold the worktree exclusively.
fn declares_required_resources(parts: &WorkItemParts, control: bool) -> bool {
    if control {
        return parts.resources.is_empty();
    }
    let session = parts.resources.contains(&ResourceRequest::session_active());
    let worktree = parts.lane != Lane::Workspace
        || parts
            .resources
            .contains(&ResourceRequest::worktree_exclusive());
    session && worktree
}

impl WorkItem {
    /// Returns the id.
    pub fn id(&self) -> ItemId {
        self.0.id
    }

    /// Returns the lane.
    pub fn lane(&self) -> &Lane {
        &self.0.lane
    }

    /// Returns the kind.
    pub fn kind(&self) -> ItemKind {
        self.0.payload.kind()
    }

    /// Returns the payload.
    pub fn payload(&self) -> &ItemPayload {
        &self.0.payload
    }

    /// Returns the state.
    pub fn state(&self) -> &ItemState {
        &self.0.state
    }

    /// Returns the lane position.
    pub fn position(&self) -> LanePosition {
        self.0.position
    }

    /// Returns the delivery.
    pub fn delivery(&self) -> Delivery {
        self.0.delivery
    }

    /// Returns the overrides.
    pub fn overrides(&self) -> TurnOverrides {
        self.0.overrides
    }

    /// Returns the retried item.
    pub fn retry_of(&self) -> Option<ItemId> {
        self.0.retry_of
    }

    /// Returns the revision.
    pub fn revision(&self) -> ItemRevision {
        self.0.revision
    }

    /// Returns the declared admission resources.
    pub fn resources(&self) -> &ResourceSet {
        &self.0.resources
    }

    /// Returns the submitter.
    pub fn submitted(&self) -> Attribution {
        self.0.submitted
    }

    /// Returns the last editor.
    pub fn edited(&self) -> Option<Attribution> {
        self.0.edited
    }

    /// Returns the claim time.
    pub fn claimed_at(&self) -> Option<Timestamp> {
        self.0.claimed_at
    }

    /// Returns the stop request time.
    pub fn cancel_requested_at(&self) -> Option<Timestamp> {
        self.0.cancel_requested_at
    }

    /// Returns the terminal time.
    pub fn finished_at(&self) -> Option<Timestamp> {
        self.0.finished_at
    }

    /// Returns `true` for a queued steer item.
    pub fn is_queued_steer(&self) -> bool {
        self.0.state == ItemState::Queued && self.0.delivery == Delivery::Steer
    }

    /// Requires the Queued state, the precondition of every queue edit.
    ///
    /// Also serves terminal rows loaded from the store, which a [`WorkQueue`] does not hold.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::NotQueued`] in any other state.
    pub fn ensure_queued(&self) -> Result<(), Error> {
        let state = self.0.state.kind();
        if state == StateKind::Queued {
            return Ok(());
        }
        let item = self.0.id;
        Err(work_queue_err!(
            NotQueued { item, state },
            format!("item is {state}, not queued")
        ))
    }

    /// Returns this item after `transition`, with its revision advanced.
    ///
    /// A claim normalises delivery, since a steer item claimed by the scheduler is a normal turn.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidTransition`] for an illegal transition,
    /// including delivery of a non-steer item.
    pub fn transitioned(&self, transition: &Transition, at: Timestamp) -> Result<Self, Error> {
        if matches!(transition, Transition::Deliver { .. }) && self.0.delivery != Delivery::Steer {
            return Err(illegal(self.0.state.kind(), transition.kind()));
        }
        let state = self.0.state.apply(transition)?;
        let mut parts = self.0.clone();
        parts.revision = parts.revision.next()?;
        match transition {
            Transition::Claim => {
                parts.claimed_at = Some(at);
                parts.delivery = Delivery::NextTurn;
            }
            Transition::RequestStop => parts.cancel_requested_at = Some(at),
            _ => {}
        }
        if state.is_terminal() {
            parts.finished_at = Some(at);
        }
        parts.state = state;
        Self::try_from(parts)
    }

    /// Applies an attributed edit and revalidates the result.
    pub(crate) fn edited_with(
        &self,
        by: Attribution,
        edit: impl FnOnce(&mut WorkItemParts),
    ) -> Result<Self, Error> {
        let mut parts = self.0.clone();
        edit(&mut parts);
        parts.revision = parts.revision.next()?;
        parts.edited = Some(by);
        Self::try_from(parts)
    }

    /// Clears a pending steer in place, keeping the position.
    pub(crate) fn reverted_to_turn(&self) -> Result<Self, Error> {
        let mut parts = self.0.clone();
        parts.delivery = Delivery::NextTurn;
        parts.revision = parts.revision.next()?;
        Self::try_from(parts)
    }

    /// Renumbers without a revision bump, since the order is unchanged.
    pub(crate) fn repositioned(&self, position: LanePosition) -> Self {
        let mut parts = self.0.clone();
        parts.position = position;
        Self(parts)
    }
}
