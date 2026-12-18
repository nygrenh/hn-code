//! Queue pane messages become revision-checked intents; the followed queue
//! tracks the selected session.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{
    ClientEvent, ConflictResolution, Intent, IntentId, Mutation, Q, QueueMove,
};
use iced::Task;

use crate::app::{App, Message};

use super::{QueueMsg, QueueProblem, RECENT_FINISHED, Target};

impl App {
    /// Applies a queue pane message.
    pub(crate) fn queue_update(&mut self, message: QueueMsg) -> Task<Message> {
        match message {
            QueueMsg::Refresh => {
                if let (Some(sink), Some(session)) = (&self.sink, self.queue.open.take())
                    && let Err(error) = sink.submit(Intent::CloseQueue(session))
                {
                    self.queue.open = Some(session);
                    self.queue.problem = Some(QueueProblem {
                        session,
                        title: "The queue could not be refreshed",
                        error: std::sync::Arc::new(error),
                        retry: true,
                    });
                    return Task::none();
                }
                self.queue.refused = None;
                self.queue.problem = None;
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
                self.queue_submit(Intent::Mutate(steer));
            }
            QueueMsg::Cancel(t) => {
                // Without a runtime the pane shows no actions.
                if self.sink.is_some() {
                    self.ask_destructive(crate::app::layers::Destructive::CancelItem(t));
                }
            }
            QueueMsg::Retry(t) => {
                let retry = Mutation::Retry {
                    session: t.session,
                    item: t.item,
                    overrides: None,
                };
                self.queue_submit(Intent::Mutate(retry));
            }
            QueueMsg::Edit(t) => return self.queue_edit(t),
            QueueMsg::EditAction(action) => {
                if let Some(editing) = self.layers.queue_edit_mut().filter(|e| e.ready()) {
                    editing.empty = false;
                    editing.content.perform(action);
                }
            }
            QueueMsg::SaveEdit => self.queue_save(),
            QueueMsg::DiscardEdit => self.layers.set_queue_edit(None),
            QueueMsg::Resolve {
                master,
                intent,
                resolution: ConflictResolution::Discard,
            } => self.ask_destructive(crate::app::layers::Destructive::DiscardConflict(Q::new(
                master, intent,
            ))),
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
                self.queue_submit(resolve);
            }
        }
        Task::none()
    }

    pub(crate) fn cancel_queue_item(&mut self, t: Target) {
        self.queue_submit(Intent::Mutate(Mutation::CancelQueueItem {
            session: t.session,
            item: t.item,
            expected_revision: Some(t.revision),
        }));
    }

    pub(crate) fn discard_queue_conflict(&mut self, target: Q<IntentId>) {
        self.queue_submit(Intent::ResolveConflict {
            master: target.master(),
            intent: *target.id(),
            resolution: ConflictResolution::Discard,
        });
    }

    fn queue_move(&mut self, t: Target, to: QueueMove) {
        let move_item = Mutation::MoveQueueItem {
            session: t.session,
            item: t.item,
            expected_revision: t.revision,
            to,
        };
        self.queue_submit(Intent::Mutate(move_item));
    }

    /// Sends the edited text against the revision the edit started from.
    fn queue_save(&mut self) {
        let Some(editing) = self.layers.queue_edit_mut().filter(|e| e.ready()) else {
            return;
        };
        let markdown = editing.content.text().trim_end().to_owned();
        if markdown.trim().is_empty() {
            editing.empty = true;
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
                Err(error) => {
                    editing.issue = Some(super::edit::EditProblem::SubmitSave(std::sync::Arc::new(
                        error,
                    )))
                }
            }
        }
    }

    /// Submits a queue change and reports immediate submission failures.
    fn queue_submit(&mut self, intent: Intent) -> bool {
        let kind = if let Intent::Mutate(mutation) = &intent {
            Some(mutation.kind())
        } else {
            None
        };
        let Some(sink) = &self.sink else {
            return false;
        };
        match sink.submit(intent) {
            Ok(_) => {
                self.queue.problem = None;
                true
            }
            Err(error) => {
                if let Some(session) = self.queue.open.or(self.active) {
                    self.queue.problem = Some(QueueProblem {
                        session,
                        title: kind
                            .and_then(crate::errors::failure_title)
                            .unwrap_or("The queue change was not sent"),
                        error: std::sync::Arc::new(error),
                        retry: false,
                    });
                }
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
        self.queue.problem = None;
        self.layers.set_queue_edit(None);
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
                self.queue.problem = Some(QueueProblem {
                    session,
                    title: "The queue could not be opened",
                    error: std::sync::Arc::new(error),
                    retry: true,
                });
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
