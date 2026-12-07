//! Editing a queued turn: the whole message is read first (`GetWorkItem`, then
//! its blob chunk by chunk, at the negotiated `max_blob_chunk`), and the edit is
//! sent against that read's revision.
use crate::prelude::*;

use std::fmt;
use std::sync::Arc;

use client_state::re_exports::{ItemId, SessionId};
use client_state::view::{
    AttemptView, BlobText, BlobTextStep, ContentView, Fetch, Intent, IntentId, IntentReply,
    IntentStatus, Q, ReadRequest, Remote, WorkItemDetailView,
};
use iced::Task;
use iced::widget::{operation, text_editor};

use crate::app::{App, Message};

use super::Target;

/// The queue editor's widget id.
pub(crate) const EDITOR_ID: &str = "queue-edit";
/// Why Edit is unavailable before the connection negotiated its chunk limit.
pub(crate) const EDIT_UNAVAILABLE: &str = "Editing needs a connected master";

/// A queued turn's text being edited.
pub(crate) struct Editing {
    /// The item; its revision is the read's once loaded.
    pub(crate) target: Target,
    /// The text.
    pub(crate) content: text_editor::Content,
    /// Whether the whole message is available.
    pub(crate) loaded: bool,
    /// An error submitting or assembling this editor's read.
    pub(crate) issue: Option<String>,
    /// The initial resource being read.
    detail: Option<ReadRequest>,
    /// Previous value of the resource, if this editor requested a refresh.
    previous: Option<Arc<IntentReply>>,
    /// Streamed chunks are assembled by this editor.
    blob: Option<(IntentId, Box<BlobText>)>,
    /// The current save, if this editor has submitted one.
    pub(crate) saving: Option<IntentId>,
    /// Execution attempts the read reported, oldest first.
    pub(crate) attempts: Vec<AttemptView>,
    /// Retries of the item the read reported, oldest first.
    pub(crate) linked: Vec<ItemId>,
}

impl fmt::Debug for Editing {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Editing")
            .field("target", &self.target)
            .field("loaded", &self.loaded)
            .field("attempts", &self.attempts)
            .field("linked", &self.linked)
            .finish_non_exhaustive()
    }
}

impl Editing {
    /// Whether the whole message is loaded and may be saved.
    pub(crate) const fn ready(&self) -> bool {
        self.loaded && self.saving.is_none()
    }

    #[cfg(test)]
    pub(crate) fn waiting(&self) -> Option<IntentId> {
        self.blob.as_ref().map(|(id, _)| *id)
    }
}

impl App {
    /// The blob chunk limit the master of `session` negotiated, if connected.
    pub(crate) fn edit_chunk(&self, session: Q<SessionId>) -> Option<u32> {
        self.model
            .master(session.master())
            .and_then(|m| m.max_blob_chunk)
            .filter(|chunk| *chunk > 0)
    }

    /// Opens the editor and reads the item's whole message; refused until the
    /// chunk limit is negotiated.
    pub(super) fn queue_edit(&mut self, t: Target) -> Task<Message> {
        self.queue.selected = Some(Q::new(t.session.master(), t.item));
        if self.edit_chunk(t.session).is_none() {
            self.notice = Some(EDIT_UNAVAILABLE.into());
            return Task::none();
        }
        let read = ReadRequest::GetWorkItem {
            session: t.session,
            item: t.item,
        };
        let previous = self.model.remote(&read).value;
        let issue = match self
            .sink
            .as_ref()
            .map(|sink| sink.submit(Intent::Read(read.clone())))
        {
            Some(Ok(_)) => None,
            Some(Err(error)) => Some(format!("The message could not be read: {error}")),
            None => Some("Editing needs a running app".into()),
        };
        self.queue.editing = Some(Editing {
            target: t,
            content: text_editor::Content::new(),
            detail: issue.is_none().then_some(read),
            previous,
            blob: None,
            loaded: false,
            issue,
            saving: None,
            attempts: Vec::new(),
            linked: Vec::new(),
        });
        operation::focus(EDITOR_ID)
    }

    pub(crate) fn edit_sync(&mut self) {
        let Some(editing) = &self.queue.editing else {
            return;
        };
        let target = client_state::view::Target::Queue(Q::new(
            editing.target.session.master(),
            editing.target.item,
        ));
        if let Some(outcome) = self.model.outcome_for(target)
            && editing.saving == Some(outcome.intent)
        {
            match &outcome.result {
                Ok(()) => self.queue.editing = None,
                Err(failure) => {
                    let reason = crate::errors::human_failure(failure);
                    if let Some(editing) = &mut self.queue.editing {
                        editing.issue = Some(reason);
                        editing.saving = None;
                    }
                }
            }
            return;
        }
        if let Some(read) = &editing.detail {
            self.edit_resource(self.model.remote(read));
        }
    }

    pub(crate) fn edit_resource(&mut self, resource: Remote<Arc<IntentReply>>) {
        let Some(editing) = &mut self.queue.editing else {
            return;
        };
        if editing.detail.is_none() {
            return;
        }
        let result = match resource.fetch {
            Fetch::Failed(failure) => {
                let reason = crate::errors::human_failure(&failure);
                editing.issue = Some(format!("The message could not be read: {reason}"));
                return;
            }
            Fetch::InFlight => {
                editing.issue = None;
                return;
            }
            Fetch::Idle => {
                let Some(reply) = resource.value else { return };
                if editing
                    .previous
                    .as_ref()
                    .is_some_and(|last| Arc::ptr_eq(last, &reply))
                {
                    return;
                }
                match reply.as_ref() {
                    IntentReply::WorkItem(detail) => self.edit_detail(detail),
                    _ => Err("unexpected answer".into()),
                }
            }
        };
        if let Some(editing) = &mut self.queue.editing {
            editing.detail = None;
            editing.previous = None;
            editing.issue = None;
        }
        self.edit_result(result);
    }

    pub(super) fn edit_observe(&mut self, id: IntentId, status: &IntentStatus) {
        let Some(editing) = &mut self.queue.editing else {
            return;
        };
        if editing
            .blob
            .as_ref()
            .is_none_or(|(waiting, _)| *waiting != id)
        {
            return;
        }
        let result = match status {
            IntentStatus::Completed(IntentReply::BlobChunk(chunk)) => {
                let Some((_, mut reader)) = editing.blob.take() else {
                    return;
                };
                reader
                    .push(chunk.clone())
                    .map_err(|error| error.to_string())
                    .and_then(|step| self.edit_step(reader, step))
            }
            IntentStatus::Failed(failure) => Err(crate::errors::human_failure(failure)),
            IntentStatus::Completed(_) => Err("unexpected answer".into()),
            IntentStatus::Queued | IntentStatus::Uncertain | IntentStatus::Conflict(_) => return,
        };
        self.edit_result(result);
    }

    fn edit_result(&mut self, result: Result<(), String>) {
        if let Err(why) = result
            && let Some(editing) = &mut self.queue.editing
        {
            editing.blob = None;
            editing.issue = Some(format!("The message could not be read: {why}"));
        }
    }

    fn edit_detail(&mut self, detail: &WorkItemDetailView) -> Result<(), String> {
        let chunk = self
            .queue
            .editing
            .as_ref()
            .and_then(|e| self.edit_chunk(e.target.session));
        let Some(editing) = &mut self.queue.editing else {
            return Err("the editor closed".into());
        };
        if *detail.item.id.id() != editing.target.item {
            return Err("another item was read".into());
        }
        editing.target.revision = detail.item.revision;
        editing.attempts.clone_from(&detail.attempts);
        editing.linked.clone_from(&detail.linked);
        match &detail.message {
            Some(ContentView::Inline(text)) => {
                self.edit_fill(text);
                Ok(())
            }
            Some(ContentView::Blob { blob, .. }) => {
                let session = editing.target.session;
                let chunk = chunk.ok_or("the connection closed")?;
                let mut reader = BlobText::new(session, blob.clone(), chunk)
                    .map_err(|error| error.to_string())?;
                let step = reader.start().map_err(|error| error.to_string())?;
                self.edit_step(Box::new(reader), step)
            }
            None => Err("the item has no message".into()),
        }
    }

    fn edit_step(&mut self, reader: Box<BlobText>, step: BlobTextStep) -> Result<(), String> {
        match step {
            BlobTextStep::Read(read) => {
                let sink = self.sink.as_ref().ok_or("the client stopped")?;
                let id = sink
                    .submit(Intent::Read(read))
                    .map_err(|error| error.to_string())?;
                if let Some(editing) = &mut self.queue.editing {
                    editing.blob = Some((id, reader));
                }
                Ok(())
            }
            BlobTextStep::Done(text) => {
                self.edit_fill(&text);
                Ok(())
            }
        }
    }

    fn edit_fill(&mut self, text: &str) {
        if let Some(editing) = &mut self.queue.editing {
            editing.loaded = true;
            editing.content = text_editor::Content::with_text(text);
            editing
                .content
                .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        }
    }
}
