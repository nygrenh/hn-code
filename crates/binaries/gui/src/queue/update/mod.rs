//! Queue pane messages become revision-checked intents; the followed queue
//! tracks the selected session.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{ClientEvent, Intent, Mutation, Q, QueueMove};
use iced::Task;

use crate::app::{App, Message};

use super::{Change, QueueMsg, RECENT_FINISHED, Target};

impl App {
    /// Applies a queue pane message.
    pub(crate) fn queue_update(&mut self, message: QueueMsg) -> Task<Message> {
        match message {
            QueueMsg::Refresh => {
                if let (Some(sink), Some(session)) = (&self.sink, self.queue.open.take())
                    && let Err(error) = sink.submit(Intent::CloseQueue(session))
                {
                    self.queue.open = Some(session);
                    self.notice = Some(format!("Could not refresh the queue: {error}"));
                    return Task::none();
                }
                self.queue.refused = None;
                self.follow_queue();
            }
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
                if let Some(editing) = self.queue.editing.as_mut().filter(|e| e.ready()) {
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
                let resolve = Intent::ResolveConflict {
                    master,
                    intent,
                    resolution,
                };
                self.queue_submit(resolve, Change::Resolve);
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

    /// Sends the edited text against the revision the edit started from.
    fn queue_save(&mut self) {
        let Some(editing) = self.queue.editing.as_mut().filter(|e| e.ready()) else {
            return;
        };
        let markdown = editing.content.text().trim_end().to_owned();
        if markdown.trim().is_empty() {
            self.notice = Some("A queued message cannot be empty".into());
            return;
        }
        let t = editing.target;
        let replace = Mutation::ReplaceQueueItem {
            session: t.session,
            item: t.item,
            expected_revision: t.revision,
            markdown,
        };
        if let Some(sink) = &self.sink {
            match sink.submit(Intent::Mutate(replace)) {
                Ok(id) => {
                    editing.saving = Some(id);
                    editing.issue = None;
                }
                Err(error) => editing.issue = Some(format!("The edit was not sent: {error}")),
            }
        }
    }

    /// Submits a queue change and reports immediate submission failures.
    fn queue_submit(&mut self, intent: Intent, change: Change) -> bool {
        let Some(sink) = &self.sink else {
            self.notice = Some("Queue changes need a running client".into());
            return false;
        };
        match sink.submit(intent) {
            Ok(_) => true,
            Err(error) => {
                self.notice = Some(format!("{} not sent: {error}", change.text()));
                false
            }
        }
    }

    pub(crate) fn queue_sync(&mut self) {
        self.follow_queue();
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

    /// Blob chunks are streamed in replies and assembled by the open editor.
    pub(crate) fn queue_observe(&mut self, message: &Message) {
        if let Message::Client(ClientEvent::Intent { id, status, .. }) = message {
            self.edit_observe(*id, status);
        }
    }
}
