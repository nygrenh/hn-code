//! The small value types of a work item.
use crate::prelude::*;

use id_base::ProfileId;

use crate::text::invalid_value;

text_enum!(
    /// The session modes.
    Mode, "mode" {
        /// Answers questions.
        Ask = "ask",
        /// Produces a plan.
        Plan = "plan",
        /// Edits and runs.
        Agent = "agent",
    }
);

/// An item's revision, the precondition of queue edits. Starts at 1.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ItemRevision(u32);

impl ItemRevision {
    /// The revision of a new item.
    pub const INITIAL: Self = Self(1);

    /// Validates a stored revision.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidValue`] for 0.
    pub fn new(revision: u32) -> Result<Self, Error> {
        if revision == 0 {
            return Err(invalid_value("item_revision"));
        }
        Ok(Self(revision))
    }

    /// Returns the number.
    pub const fn get(self) -> u32 {
        self.0
    }

    pub(crate) fn next(self) -> Result<Self, Error> {
        self.0
            .checked_add(1)
            .map(Self)
            .ok_or_else(|| invalid_value("item_revision"))
    }
}

/// A sparse position within a lane.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct LanePosition(i64);

impl LanePosition {
    /// The position of control rows, which are never ordered.
    pub const ZERO: Self = Self(0);

    /// Wraps a stored position.
    pub const fn new(position: i64) -> Self {
        Self(position)
    }

    /// Returns the number.
    pub const fn get(self) -> i64 {
        self.0
    }
}

/// When a turn reaches the model.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Delivery {
    /// As its own turn.
    NextTurn,
    /// At the running turn's next tool-round boundary.
    Steer,
}

/// Per-turn choices; `None` uses the session default.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct TurnOverrides {
    /// The model profile.
    pub profile: Option<ProfileId>,
    /// The mode.
    pub mode: Option<Mode>,
}

impl TurnOverrides {
    /// Returns `true` when nothing is overridden.
    pub fn is_empty(&self) -> bool {
        self.profile.is_none() && self.mode.is_none()
    }
}
