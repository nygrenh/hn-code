//! Editing a queued turn: the whole message is read first (`GetWorkItem`, then
//! its blob chunk by chunk, at the negotiated `max_blob_chunk`), and the edit is
//! sent against that read's revision.
use crate::prelude::*;

use std::fmt;

use client_state::re_exports::{ItemId, SessionId};
use client_state::view::{
    AttemptView, BlobText, BlobTextStep, ContentView, Intent, IntentId, IntentReply, IntentStatus,
    Q, ReadRequest, WorkItemDetailView,
};
use iced::Task;
use iced::widget::{operation, text_editor};

use crate::app::{App, Message};

use super::Target;

/// The queue editor's widget id.
pub(crate) const EDITOR_ID: &str = "queue-edit";
/// Why Edit is unavailable before the connection negotiated its chunk limit.
pub(crate) const EDIT_UNAVAILABLE: &str = "Editing needs a connected master";

/// How far reading the message to edit has come.
#[derive(Debug)]
pub(crate) enum Load {
    /// Waiting on `GetWorkItem`.
    Item(IntentId),
    /// Waiting on a chunk of the message blob.
    Blob(IntentId, Box<BlobText>),
    /// The whole message is in the editor.
    Ready,
    /// The read failed; nothing can be saved.
    Failed(String),
}

/// A queued turn's text being edited.
pub(crate) struct Editing {
    /// The item; its revision is the read's once loaded.
    pub(crate) target: Target,
    /// The text.
    pub(crate) content: text_editor::Content,
    /// The read of the whole message.
    pub(crate) load: Load,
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
            .field("load", &self.load)
            .field("attempts", &self.attempts)
            .field("linked", &self.linked)
            .finish_non_exhaustive()
    }
}

impl Editing {
    /// Whether the whole message is loaded and may be saved.
    pub(crate) const fn ready(&self) -> bool {
        matches!(self.load, Load::Ready)
    }

    /// The read this edit waits on.
    pub(crate) const fn waiting(&self) -> Option<IntentId> {
        match self.load {
            Load::Item(id) | Load::Blob(id, _) => Some(id),
            Load::Ready | Load::Failed(_) => None,
        }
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
        let read = Intent::Read(ReadRequest::GetWorkItem {
            session: t.session,
            item: t.item,
        });
        let load = match self.sink.as_ref().map(|sink| sink.submit(read)) {
            Some(Ok(id)) => Load::Item(id),
            Some(Err(error)) => Load::Failed(format!("The message could not be read: {error}")),
            None => Load::Failed("Editing needs a running client".into()),
        };
        self.queue.editing = Some(Editing {
            target: t,
            content: text_editor::Content::new(),
            load,
            attempts: Vec::new(),
            linked: Vec::new(),
        });
        operation::focus(EDITOR_ID)
    }

    /// Feeds the editor's pending read with its outcome.
    pub(super) fn edit_observe(&mut self, id: IntentId, status: &IntentStatus) {
        let Some(editing) = &mut self.queue.editing else {
            return;
        };
        if editing.waiting() != Some(id) {
            return;
        }
        let load = std::mem::replace(&mut editing.load, Load::Ready);
        let next = match (load, status) {
            (Load::Item(_), IntentStatus::Completed(IntentReply::WorkItem(detail))) => {
                self.edit_detail(detail)
            }
            (Load::Blob(_, mut reader), IntentStatus::Completed(IntentReply::BlobChunk(chunk))) => {
                match reader.push(chunk.clone()) {
                    Ok(step) => self.edit_step(reader, step),
                    Err(error) => Err(error.to_string()),
                }
            }
            (_, IntentStatus::Failed(failure)) => Err(failure.to_string()),
            (_, IntentStatus::Completed(_)) => Err("unexpected answer".into()),
            // Not finished yet.
            (load, _) => Ok(load),
        };
        let load = next.unwrap_or_else(|why| {
            let text = format!("The message could not be read: {why}");
            self.notice = Some(text.clone());
            Load::Failed(text)
        });
        if let Some(editing) = &mut self.queue.editing {
            editing.load = load;
        }
    }

    fn edit_detail(&mut self, detail: &WorkItemDetailView) -> Result<Load, String> {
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
                Ok(Load::Ready)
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

    fn edit_step(&mut self, reader: Box<BlobText>, step: BlobTextStep) -> Result<Load, String> {
        match step {
            BlobTextStep::Read(read) => {
                let sink = self.sink.as_ref().ok_or("the client stopped")?;
                let id = sink
                    .submit(Intent::Read(read))
                    .map_err(|error| error.to_string())?;
                Ok(Load::Blob(id, reader))
            }
            BlobTextStep::Done(text) => {
                self.edit_fill(&text);
                Ok(Load::Ready)
            }
            _ => Err("unknown read step".into()),
        }
    }

    fn edit_fill(&mut self, text: &str) {
        if let Some(editing) = &mut self.queue.editing {
            editing.content = text_editor::Content::with_text(text);
            editing
                .content
                .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        }
    }
}
