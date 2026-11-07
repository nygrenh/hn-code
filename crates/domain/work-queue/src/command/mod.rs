//! Validated queue commands: the input of [`WorkQueue`] and of the idempotency digest.
use crate::prelude::*;

use id_base::ItemId;

use crate::{StopScope, Title, TurnOverrides};

/// Where to put an item in its own lane.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MoveTo {
    /// Before every queued item.
    Head,
    /// After every item.
    Tail,
    /// Directly before a queued item of the same lane.
    Before(ItemId),
    /// Directly after a queued or executing item of the same lane.
    After(ItemId),
}

/// A request to add an item at the tail of a lane.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnqueueCommand {
    lane: Lane,
    payload: ItemPayload,
    overrides: TurnOverrides,
    delivery: Delivery,
}

impl EnqueueCommand {
    /// Validates a request.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidItem`] when the payload does not belong in
    /// `lane`, is a control record, or carries overrides or steer its kind forbids.
    pub fn new(
        lane: Lane,
        payload: ItemPayload,
        overrides: TurnOverrides,
        delivery: Delivery,
    ) -> Result<Self, Error> {
        let kind = payload.kind();
        if matches!(payload, ItemPayload::Control(_)) || lane.kind() != kind.lane_kind() {
            return Err(work_queue_err!(
                InvalidItem { field: "lane" },
                format!("{kind} items do not belong in the {} lane", lane.kind())
            ));
        }
        if delivery == Delivery::Steer && !kind.allows_steer() {
            return Err(work_queue_err!(
                InvalidItem { field: "delivery" },
                format!("{kind} items cannot steer")
            ));
        }
        if !overrides.is_empty() && !kind.allows_overrides() {
            return Err(work_queue_err!(
                InvalidItem { field: "overrides" },
                format!("{kind} items take no overrides")
            ));
        }
        Ok(Self {
            lane,
            payload,
            overrides,
            delivery,
        })
    }

    /// Returns the lane.
    pub fn lane(&self) -> &Lane {
        &self.lane
    }

    /// Returns the payload.
    pub fn payload(&self) -> &ItemPayload {
        &self.payload
    }

    /// Returns the overrides.
    pub fn overrides(&self) -> TurnOverrides {
        self.overrides
    }

    /// Returns the requested delivery.
    pub fn delivery(&self) -> Delivery {
        self.delivery
    }
}

/// A request to retry a terminal item. `overrides` of `None` copies the original's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RetryCommand {
    /// The item to retry.
    pub item: ItemId,
    /// The new overrides, turn-family items only.
    pub overrides: Option<TurnOverrides>,
}

/// An edit of a queued item, preconditioned on that item's own revision.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EditCommand {
    /// Moves the item within its lane.
    Move {
        /// The item.
        item: ItemId,
        /// The revision the client saw.
        expected: ItemRevision,
        /// The new place.
        to: MoveTo,
    },
    /// Replaces the payload within the kind's family.
    Replace {
        /// The item.
        item: ItemId,
        /// The revision the client saw.
        expected: ItemRevision,
        /// The new payload.
        payload: ItemPayload,
    },
    /// Changes the steer flag, the overrides, or both.
    SetOptions {
        /// The item.
        item: ItemId,
        /// The revision the client saw.
        expected: ItemRevision,
        /// The new delivery, if changing.
        delivery: Option<Delivery>,
        /// The new overrides, if changing.
        overrides: Option<TurnOverrides>,
    },
    /// Cancels the item; `None` skips the revision check.
    Cancel {
        /// The item.
        item: ItemId,
        /// The revision the client saw, if any.
        expected: Option<ItemRevision>,
    },
}

impl EditCommand {
    /// Returns the edited item.
    pub fn item(&self) -> ItemId {
        match self {
            Self::Move { item, .. }
            | Self::Replace { item, .. }
            | Self::SetOptions { item, .. }
            | Self::Cancel { item, .. } => *item,
        }
    }
}

/// Every session-scoped queue command with an idempotency record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkCommand {
    /// Adds an item.
    Enqueue(EnqueueCommand),
    /// Retries a terminal item.
    Retry(RetryCommand),
    /// Edits a queued item.
    Edit(EditCommand),
    /// Stops items.
    Stop(StopScope),
    /// Renames the session.
    SetTitle(Title),
}
