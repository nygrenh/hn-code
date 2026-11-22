//! Queue pane messages become revision-checked intents; the followed queue
//! tracks the selected session.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{
    ClientEvent, Intent, IntentFailure, IntentStatus, Mutation, Q, QueueMove,
};
use iced::Task;
use iced::widget::{operation, text_editor};

use crate::app::{App, Message};

use super::{Change, Editing, QueueMsg, RECENT_FINISHED, Target, conflicts, track};

/// The queue editor's widget id.
pub(crate) const EDITOR_ID: &str = "queue-edit";

impl App {
    /// Applies a queue pane message.
    pub(crate) fn queue_update(&mut self, message: QueueMsg) -> Task<Message> {
        match message {
            QueueMsg::Select(item) => self.queue.selected = Some(item),
            QueueMsg::Move(t, to) => self.queue_move(t, to),
            QueueMsg::Steer(t, delivery) => {
                let steer = Mutation::SetQueueItemOptions {
                    session: t.session,
                    item: t.item,
                    expected_revision: t.revision,
                    delivery: Some(delivery),
                    overrides: None,
                };
                self.queue_submit(Intent::Mutate(steer), Change::Steer);
            }
            QueueMsg::Cancel(t) => {
                let cancel = Mutation::CancelQueueItem {
                    session: t.session,
                    item: t.item,
                    expected_revision: Some(t.revision),
                };
                self.queue_submit(Intent::Mutate(cancel), Change::Cancel);
            }
            QueueMsg::Retry(t) => {
                let retry = Mutation::Retry {
                    session: t.session,
                    item: t.item,
                    overrides: None,
                };
                self.queue_submit(Intent::Mutate(retry), Change::Retry);
            }
            QueueMsg::Edit(t) => return self.queue_edit(t),
            QueueMsg::EditAction(action) => {
                if let Some(editing) = &mut self.queue.editing {
                    editing.content.perform(action);
                }
            }
            QueueMsg::SaveEdit => self.queue_save(),
            QueueMsg::DiscardEdit => self.queue.editing = None,
            QueueMsg::Resolve {
                master,
                intent,
                resolution,
            } => {
                if !self.queue.resolving.insert(intent) {
                    return Task::none();
                }
                let resolve = Intent::ResolveConflict {
                    master,
                    intent,
                    resolution,
                };
                if !self.queue_submit(resolve, Change::Resolve) {
                    self.queue.resolving.remove(&intent);
                }
            }
        }
        Task::none()
    }

    fn queue_move(&mut self, t: Target, to: QueueMove) {
        let move_item = Mutation::MoveQueueItem {
            session: t.session,
            item: t.item,
            expected_revision: t.revision,
            to,
        };
        self.queue_submit(Intent::Mutate(move_item), Change::Move);
    }

    /// Opens the editor on the item's shown text.
    fn queue_edit(&mut self, t: Target) -> Task<Message> {
        let text = self
            .model
            .queue(t.session)
            .and_then(|view| view.row(t.item))
            .map(|row| row.item.preview.clone())
            .unwrap_or_default();
        let mut content = text_editor::Content::with_text(&text);
        content.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        self.queue.selected = Some(Q::new(t.session.master(), t.item));
        self.queue.editing = Some(Editing { target: t, content });
        operation::focus(EDITOR_ID)
    }

    /// Sends the edited text against the revision the edit started from.
    fn queue_save(&mut self) {
        let Some(editing) = self.queue.editing.take() else {
            return;
        };
        let markdown = editing.content.text().trim_end().to_owned();
        if markdown.trim().is_empty() {
            self.notice = Some("A queued message cannot be empty".into());
            self.queue.editing = Some(editing);
            return;
        }
        let t = editing.target;
        let replace = Mutation::ReplaceQueueItem {
            session: t.session,
            item: t.item,
            expected_revision: t.revision,
            markdown,
        };
        if !self.queue_submit(Intent::Mutate(replace), Change::Replace) {
            self.queue.editing = Some(editing);
        }
    }

    /// Submits a queue intent and remembers what it was for.
    fn queue_submit(&mut self, intent: Intent, change: Change) -> bool {
        let Some(sink) = &self.sink else {
            self.notice = Some("Queue changes need a running client".into());
            return false;
        };
        match sink.submit(intent) {
            Ok(id) => {
                track(&mut self.queue.sent, id, change);
                true
            }
            Err(error) => {
                self.notice = Some(format!("{} not sent: {error}", change.text()));
                false
            }
        }
    }

    /// Runs after every message: follows the selected session's queue and
    /// forgets answered conflicts that are no longer held.
    pub(crate) fn queue_sync(&mut self) {
        self.follow_queue();
        let held: Vec<_> = self
            .queue
            .open
            .and_then(|session| self.model.queue(session))
            .map(|view| conflicts(view).iter().map(|c| c.intent).collect())
            .unwrap_or_default();
        self.queue.resolving.retain(|intent| held.contains(intent));
    }

    /// Follows the selected session's queue and stops following the previous one.
    fn follow_queue(&mut self) {
        let want = self.active.filter(|_| self.sink.is_some());
        if self.queue.open == want || (want.is_some() && want == self.queue.refused) {
            return;
        }
        self.queue.selected = None;
        self.queue.editing = None;
        let Some(sink) = self.sink.clone() else {
            self.queue.open = None;
            return;
        };
        if let Some(old) = self.queue.open.take()
            && let Err(error) = sink.submit(Intent::CloseQueue(old))
        {
            tracing::warn!(%error, "queue not closed");
        }
        let Some(session) = want else { return };
        let open = Intent::OpenQueue {
            session,
            include_terminal: RECENT_FINISHED,
        };
        match sink.submit(open) {
            Ok(_) => {
                self.queue.open = Some(session);
                self.queue.refused = None;
            }
            Err(error) => {
                self.queue.refused = Some(session);
                self.notice = Some(format!("The queue could not be opened: {error}"));
            }
        }
    }

    /// Notes queue intent outcomes: conflict reasons, settled answers, failures.
    pub(crate) fn queue_observe(&mut self, message: &Message) {
        let Message::Client(ClientEvent::Intent { id, status }) = message else {
            return;
        };
        match status {
            IntentStatus::Conflict(failure) => {
                self.queue.resolving.remove(id);
                track(&mut self.queue.reasons, *id, failure.message.clone());
            }
            IntentStatus::Completed(_) => {
                self.queue.resolving.remove(id);
                self.queue.reasons.remove(id);
                self.queue.sent.remove(id);
            }
            IntentStatus::Failed(failure) => {
                self.queue.resolving.remove(id);
                self.queue.reasons.remove(id);
                if let Some(change) = self.queue.sent.remove(id)
                    && !matches!(failure, IntentFailure::Discarded)
                {
                    self.notice = Some(format!("{} failed: {failure}", change.text()));
                }
            }
            _ => {}
        }
    }
}
