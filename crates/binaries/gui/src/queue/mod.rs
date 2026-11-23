//! The queue pane: the selected session's lanes, revision-checked edits and
//! conflict answers (S3-1 §3.5).
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use client_state::re_exports::{ItemId, MasterId, SessionId};
use client_state::view::{ConflictResolution, Delivery, IntentId, Q, QueueMove, QueueView};
use iced::widget::text_editor;

use crate::model::Model;

pub(crate) use rows::{LaneRows, QueueKey, Row, Shown, conflicts, lanes};
pub(crate) use view::view;

mod rows;
mod update;
mod view;

/// Recent finished items a queue snapshot includes, so failed ones can be retried.
pub(crate) const RECENT_FINISHED: u16 = 16;
/// Queue intents whose outcome or conflict reason is remembered; oldest first out.
pub(crate) const MAX_TRACKED: usize = 256;

/// The item an action is for, at the revision the pane showed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Target {
    /// The session.
    pub(crate) session: Q<SessionId>,
    /// The item.
    pub(crate) item: ItemId,
    /// The item's shown revision.
    pub(crate) revision: u32,
}

/// What the queue pane asks for.
#[derive(Clone, Debug)]
pub(crate) enum QueueMsg {
    /// Selects a row's item.
    Select(Q<ItemId>),
    /// Moves an item within its lane.
    Move(Target, QueueMove),
    /// Sets a queued turn's delivery: the steer toggle.
    Steer(Target, Delivery),
    /// Cancels a queued item.
    Cancel(Target),
    /// Retries a failed, interrupted or stopped item.
    Retry(Target),
    /// Starts editing a queued turn's text.
    Edit(Target),
    /// An edit to the text being edited.
    EditAction(text_editor::Action),
    /// Replaces the queued turn's text with the edited one.
    SaveEdit,
    /// Drops the edit.
    DiscardEdit,
    /// Answers a held conflict.
    Resolve {
        /// The master.
        master: MasterId,
        /// The conflicted change.
        intent: IntentId,
        /// Rebase or discard.
        resolution: ConflictResolution,
    },
}

/// What a submitted queue intent was for, for its failure notice.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Change {
    Move,
    Steer,
    Cancel,
    Retry,
    Replace,
    Resolve,
}

impl Change {
    const fn text(self) -> &'static str {
        match self {
            Self::Move => "Move",
            Self::Steer => "Steer change",
            Self::Cancel => "Cancel",
            Self::Retry => "Retry",
            Self::Replace => "Edit",
            Self::Resolve => "Conflict answer",
        }
    }
}

/// A queued turn's text being edited against a shown revision.
pub(crate) struct Editing {
    /// The item and the revision the edit was started from.
    pub(crate) target: Target,
    /// The text.
    pub(crate) content: text_editor::Content,
}

impl fmt::Debug for Editing {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Editing")
            .field("target", &self.target)
            .finish_non_exhaustive()
    }
}

/// Queue pane state: the followed queue, selection, edit and tracked intents.
#[derive(Debug, Default)]
pub(crate) struct QueueUi {
    /// The session whose queue is followed.
    pub(crate) open: Option<Q<SessionId>>,
    /// A session whose queue could not be opened; not retried until reselected.
    refused: Option<Q<SessionId>>,
    /// The selected item.
    pub(crate) selected: Option<Q<ItemId>>,
    /// The text being edited.
    pub(crate) editing: Option<Editing>,
    /// Queue intents sent from here, by id.
    sent: BTreeMap<IntentId, Change>,
    /// Why held changes conflicted, from their status events.
    reasons: BTreeMap<IntentId, String>,
    /// Conflicts answered and not yet settled.
    pub(crate) resolving: BTreeSet<IntentId>,
}

impl QueueUi {
    /// Why `intent` conflicted, when its status said so.
    pub(crate) fn reason(&self, intent: IntentId) -> Option<&str> {
        self.reasons.get(&intent).map(String::as_str)
    }
}

/// Inserts into a map keyed by increasing ids, dropping the oldest past the bound.
fn track<V>(map: &mut BTreeMap<IntentId, V>, id: IntentId, value: V) {
    map.insert(id, value);
    while map.len() > MAX_TRACKED {
        drop(map.pop_first());
    }
}

impl Model {
    /// The followed queue of `session`.
    pub(crate) fn queue(&self, session: Q<SessionId>) -> Option<&QueueView> {
        self.queues.get(&session).map(AsRef::as_ref)
    }
}
