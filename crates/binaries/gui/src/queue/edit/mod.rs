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

pub(crate) use problem::EditProblem;

mod problem;

/// The queue editor's widget id.
pub(crate) const EDITOR_ID: &str = "queue-edit";
pub(crate) fn focus_editor() -> Task<Message> {
    operation::focus(EDITOR_ID)
}

/// Why Edit is unavailable before the connection negotiated its chunk limit.
pub(crate) const EDIT_UNAVAILABLE: &str = "Editing needs a connected master";

/// A queued turn's text being edited.
pub(crate) struct Editing {
    /// The item; its revision is the read's once loaded.
    pub(crate) target: Target,
    /// The text.
    pub(crate) content: text_editor::Content,
    pub(crate) original: String,
    /// Whether the whole message is available.
    pub(crate) loaded: bool,
    /// An error submitting or assembling this editor's read.
    pub(crate) issue: Option<EditProblem>,
    /// Save was pressed on an empty message.
    pub(crate) empty: bool,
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

    /// The read of the message in flight.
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
            // The Edit button is disabled with EDIT_UNAVAILABLE as its reason.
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
            Some(Err(error)) => Some(EditProblem::SubmitRead(Arc::new(error))),
            None => Some(EditProblem::NoConnection),
        };
        self.layers.set_queue_edit(Some(Editing {
            target: t,
            content: text_editor::Content::new(),
            original: String::new(),
            detail: issue.is_none().then_some(read),
            previous,
            blob: None,
            loaded: false,
            issue,
            empty: false,
            saving: None,
            attempts: Vec::new(),
            linked: Vec::new(),
        }));
        operation::focus(EDITOR_ID)
    }

    pub(crate) fn edit_sync(&mut self) {
        let Some(editing) = self.layers.queue_edit() else {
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
                Ok(()) => self.layers.set_queue_edit(None),
                Err(failure) => {
                    if let Some(editing) = self.layers.queue_edit_mut() {
                        editing.issue = Some(EditProblem::Save(failure.clone()));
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
        let Some(editing) = self.layers.queue_edit_mut() else {
            return;
        };
        if editing.detail.is_none() {
            return;
        }
        let result = match resource.fetch {
            Fetch::Failed(failure) => {
                editing.issue = Some(EditProblem::Read(failure));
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
                    IntentReply::Done
                    | IntentReply::Project(..)
                    | IntentReply::Session(..)
                    | IntentReply::Profile(..)
                    | IntentReply::Enqueued(..)
                    | IntentReply::StopAccepted(..)
                    | IntentReply::Projects(..)
                    | IntentReply::Sessions { .. }
                    | IntentReply::SessionDetail(..)
                    | IntentReply::Profiles { .. }
                    | IntentReply::SessionDefaults(..)
                    | IntentReply::ModelServer(..)
                    | IntentReply::ProjectEnvironment(..)
                    | IntentReply::EnvironmentSource(..)
                    | IntentReply::MasterInfo(..)
                    | IntentReply::Models(..)
                    | IntentReply::LocalModels(..)
                    | IntentReply::ProbedLocalModels(..)
                    | IntentReply::BlobChunk(..)
                    | IntentReply::ScratchPage(..)
                    | IntentReply::ScratchChunk(..)
                    | IntentReply::Children(..)
                    | IntentReply::Scripts(..)
                    | IntentReply::ToolArgs(..)
                    | IntentReply::ApprovalResponded(..)
                    | IntentReply::PlanResponded(..)
                    | IntentReply::ChoiceResponded(..)
                    | IntentReply::SummaryChoice(_)
                    | IntentReply::QueueItemEdited(..)
                    | IntentReply::SessionDeleted(..)
                    | IntentReply::Queue { .. }
                    | IntentReply::Approvals { .. }
                    | IntentReply::Devices(..)
                    | IntentReply::Device(..)
                    | IntentReply::Invites(..)
                    | IntentReply::InviteCreated(..)
                    | IntentReply::InviteRevoked(..) => Err(EditProblem::UnexpectedReply),
                }
            }
        };
        if let Some(editing) = self.layers.queue_edit_mut() {
            editing.detail = None;
            editing.previous = None;
            editing.issue = None;
        }
        self.edit_result(result);
    }

    pub(crate) fn edit_observe(&mut self, id: IntentId, status: &IntentStatus) {
        let Some(editing) = self.layers.queue_edit_mut() else {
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
                    .map_err(EditProblem::InvalidContent)
                    .and_then(|step| self.edit_step(reader, step))
            }
            IntentStatus::Failed(failure) => Err(EditProblem::Read(failure.clone())),
            IntentStatus::Completed(_) => Err(EditProblem::UnexpectedReply),
            IntentStatus::Queued | IntentStatus::Uncertain | IntentStatus::Conflict(_) => return,
        };
        self.edit_result(result);
    }

    fn edit_result(&mut self, result: Result<(), EditProblem>) {
        if let Err(why) = result
            && let Some(editing) = self.layers.queue_edit_mut()
        {
            editing.blob = None;
            editing.issue = Some(why);
        }
    }

    fn edit_detail(&mut self, detail: &WorkItemDetailView) -> Result<(), EditProblem> {
        let chunk = self
            .layers
            .queue_edit()
            .and_then(|e| self.edit_chunk(e.target.session));
        let Some(editing) = self.layers.queue_edit_mut() else {
            return Err(EditProblem::EditorClosed);
        };
        if *detail.item.id.id() != editing.target.item {
            return Err(EditProblem::ItemMismatch);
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
                let chunk = chunk.ok_or(EditProblem::NoConnection)?;
                let mut reader = BlobText::new(session, blob.clone(), chunk)
                    .map_err(EditProblem::InvalidContent)?;
                let step = reader.start().map_err(EditProblem::InvalidContent)?;
                self.edit_step(Box::new(reader), step)
            }
            None => Err(EditProblem::MissingMessage),
        }
    }

    fn edit_step(&mut self, reader: Box<BlobText>, step: BlobTextStep) -> Result<(), EditProblem> {
        match step {
            BlobTextStep::Read(read) => {
                let sink = self.sink.as_ref().ok_or(EditProblem::NoConnection)?;
                let id = sink
                    .submit(Intent::Read(read))
                    .map_err(|error| EditProblem::SubmitRead(Arc::new(error)))?;
                if let Some(editing) = self.layers.queue_edit_mut() {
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
        if let Some(editing) = self.layers.queue_edit_mut() {
            editing.loaded = true;
            editing.original = text.to_owned();
            editing.content = text_editor::Content::with_text(text);
            editing
                .content
                .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        }
    }
}
