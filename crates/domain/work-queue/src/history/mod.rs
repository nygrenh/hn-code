//! An item's execution attempts and the retries of it, for `GetWorkItem`.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use id_base::ItemId;
use time_base::Timestamp;

use crate::AttemptState;

/// One execution attempt of an item. A passive record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AttemptSummary {
    /// 1-based position among the item's attempts in start order.
    pub number: u32,
    /// When it started.
    pub started_at: Timestamp,
    /// When it finished; `None` while it is open.
    pub finished_at: Option<Timestamp>,
}

impl AttemptSummary {
    /// `Finished` once it has a finish time.
    #[must_use]
    pub const fn state(&self) -> AttemptState {
        if self.finished_at.is_some() {
            AttemptState::Finished
        } else {
            AttemptState::Started
        }
    }
}

/// The newest attempts of an item and the newest items retrying it, each oldest first.
/// A passive record.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ItemHistory {
    /// Attempts in start order.
    pub attempts: Vec<AttemptSummary>,
    /// Items whose `retry_of` names this item, in submission order.
    pub linked: Vec<ItemId>,
}
