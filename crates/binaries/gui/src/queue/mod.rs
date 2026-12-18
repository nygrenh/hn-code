//! The queue pane: the selected session's lanes, revision-checked edits and
//! conflict answers (S3-1 §3.5).
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{ItemId, MasterId, SessionId};
use client_state::view::{ConflictResolution, Delivery, IntentId, Q, QueueMove, QueueView};
use iced::widget::text_editor;

use crate::model::Model;

#[cfg(test)]
pub(crate) use detail::{attempt_line, linked_line};
pub(crate) use edit::{EDIT_UNAVAILABLE, Editing, focus_editor};
pub(crate) use rows::{
    LaneRows, QueueKey, Row, Section, Shown, attention, conflicts, lanes, sections,
};
pub(crate) use view::view;

mod detail;
mod edit;
mod rows;
mod update;
mod view;

/// Recent finished items a queue snapshot includes, so failed ones can be retried.
pub(crate) const RECENT_FINISHED: u16 = 16;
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
    Refresh,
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

/// Queue pane state: the followed queue, selection, edit and tracked intents.
#[derive(Debug, Default)]
pub(crate) struct QueueUi {
    /// The session whose queue is followed.
    pub(crate) open: Option<Q<SessionId>>,
    /// A session whose queue could not be opened; not retried until reselected.
    refused: Option<Q<SessionId>>,
    /// The selected item.
    pub(crate) selected: Option<Q<ItemId>>,
    /// The last failed queue operation; the pane shows it until the next success.
    pub(crate) problem: Option<QueueProblem>,
}

/// A queue operation that failed, shown inline in the Queue pane.
#[derive(Debug)]
pub(crate) struct QueueProblem {
    pub(crate) session: Q<SessionId>,
    pub(crate) title: &'static str,
    pub(crate) error: std::sync::Arc<Error>,
    /// Whether Try again reopens the queue.
    pub(crate) retry: bool,
}

/// The top bar button that opens a closed queue holding failed items.
pub(crate) fn badge(app: &crate::app::App) -> Option<crate::ui::Action> {
    use crate::ui::{Action, ActionKind, ActionState, Tip};

    if app.workbench.is_visible(crate::dock::Pane::Queue) {
        return None;
    }
    let view = app.model.queue(app.active?)?;
    let n = attention(view);
    if n == 0 {
        return None;
    }
    let command = crate::app::CommandId::FocusPane(crate::dock::Pane::Queue);
    Some(
        Action::new(
            client_present::plural(n as u64, "queue problem", "queue problems"),
            ActionKind::Ghost,
            ActionState::Enabled(command.press()),
        )
        .icon(crate::icons::Icon::Alert)
        .tip(Tip::new("Open Queue")),
    )
}

impl Model {
    /// The followed queue of `session`.
    pub(crate) fn queue(&self, session: Q<SessionId>) -> Option<&QueueView> {
        self.queues.get(&session).map(AsRef::as_ref)
    }
}
