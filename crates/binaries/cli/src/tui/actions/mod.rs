//! What the event loop does with the render thread's events and the
//! composer's slash commands: every action becomes a runtime intent.
use crate::prelude::*;

use client_state::re_exports::ApprovalId;
use client_state::view::{
    AllowRule, ApprovalDecision, Delivery, Intent, IntentId, IntentReply, IntentStatus, Mutation,
    ReadRequest, SessionView, StopRequest,
};
use tui_inline::QueueAction;

use super::args::ArgsRead;
use super::commands::{self, ModelChoice, Slash};
use super::render::{RenderMsg, UiEvent};
use super::{Ui, attention};

mod calls;
pub(crate) mod choice;
mod files;
pub(crate) mod plan;
pub(crate) mod summary;

impl Ui<'_> {
    /// Handles one render-thread event; `false` quits.
    pub(super) async fn on_ui(&mut self, event: UiEvent) -> Result<bool, Error> {
        match event {
            UiEvent::Submitted { text, delivery } => return self.submit(&text, delivery).await,
            UiEvent::Respond {
                approval,
                decision,
                remember,
            } => self.respond(approval, decision, remember).await?,
            UiEvent::NextApproval => {
                let snapshot = self.client.handle().snapshot();
                self.selected = snapshot
                    .session(self.session)
                    .and_then(|view| attention::next_approval(view, self.selected));
                self.paint().await?;
            }
            UiEvent::AnswerPlan {
                plan,
                leaf,
                choice,
                note,
            } => self.answer_plan(plan, leaf, choice, &note).await?,
            UiEvent::LeftPlan => {
                self.reopened = None;
                self.paint().await?;
            }
            UiEvent::AnswerChoice { choice, writer } => self.answer_choice(choice, writer).await?,
            UiEvent::UseOldModel { item, profile } => self.use_old_model(item, profile).await?,
            UiEvent::RemoveRequest(item) => self.remove_request(item).await?,
            UiEvent::RereadChoice => {
                self.question.again();
                self.paint().await?;
            }
            UiEvent::DenyScript(approval) => self.deny_script(approval).await?,
            UiEvent::Stop => self.stop().await?,
            UiEvent::Queue(action) => self.queue_edit(action).await?,
            UiEvent::Calls(action) => self.on_calls_key(action).await?,
            UiEvent::SwitchBranch(leaf) => {
                let switch = Mutation::SetActiveBranch {
                    session: self.session,
                    leaf,
                };
                self.intent(Intent::Mutate(switch)).await?;
            }
            UiEvent::Regenerate(turn) => {
                let regenerate = Mutation::Regenerate {
                    session: self.session,
                    turn,
                    overrides: std::mem::take(&mut self.next),
                };
                self.intent(Intent::Mutate(regenerate)).await?;
            }
            UiEvent::EditResend { turn, text } => {
                let edit = Mutation::EditAndResend {
                    session: self.session,
                    turn,
                    markdown: text,
                    overrides: std::mem::take(&mut self.next),
                };
                self.intent(Intent::Mutate(edit)).await?;
            }
            UiEvent::Resolve { intent, resolution } => {
                let resolve = Intent::ResolveConflict {
                    master: self.master,
                    intent,
                    resolution,
                };
                if let Err(error) = self.client.handle().intent(resolve) {
                    self.send(RenderMsg::Notice(format!("not sent: {}", error.message())))
                        .await?;
                }
            }
            UiEvent::Notice(text) => self.send(RenderMsg::Notice(text)).await?,
            UiEvent::WakeAt(at) => self.wake = Some(at.into()),
            UiEvent::Quit => return Ok(false),
        }
        Ok(true)
    }

    /// Sends a message or runs a slash command; `false` quits.
    async fn submit(&mut self, text: &str, delivery: Delivery) -> Result<bool, Error> {
        match commands::parse(text) {
            Some(Slash::Quit) => return Ok(false),
            Some(Slash::Stop) => self.stop().await?,
            Some(Slash::Mode(mode)) => {
                self.next.mode = mode;
                self.send(RenderMsg::Notice(commands::next_text(&self.next)))
                    .await?;
            }
            Some(Slash::Model(ModelChoice::Default)) => {
                self.next.profile = None;
                self.send(RenderMsg::Notice(commands::next_text(&self.next)))
                    .await?;
            }
            Some(Slash::Model(ModelChoice::Id(profile))) => {
                self.next.profile = Some(profile);
                self.send(RenderMsg::Notice(commands::next_text(&self.next)))
                    .await?;
            }
            Some(Slash::Model(ModelChoice::Name(name))) => self.lookup_profile(name).await?,
            Some(Slash::AnswerPlan) => self.reopen_plan().await?,
            Some(Slash::Context) => self.context_details().await?,
            Some(Slash::Summarise(ask)) => self.summarise(ask).await?,
            Some(Slash::Summary) => self.print_summary().await?,
            Some(Slash::UndoSummary) => self.undo_summary().await?,
            Some(Slash::RedoSummary) => self.redo_summary().await?,
            Some(Slash::Files(path)) => self.open_files(&path).await?,
            Some(Slash::More) => self.more_files().await?,
            Some(Slash::Unknown(message)) => self.send(RenderMsg::Notice(message)).await?,
            None => {
                let send = Mutation::SendTurn {
                    session: self.session,
                    markdown: text.to_owned(),
                    overrides: std::mem::take(&mut self.next),
                    delivery,
                };
                self.intent(Intent::Mutate(send)).await?;
            }
        }
        Ok(true)
    }

    /// Asks for the profile list; the reply sets the override.
    async fn lookup_profile(&mut self, name: String) -> Result<(), Error> {
        let read = Intent::Read(ReadRequest::ListProfiles(self.master));
        match self.client.handle().intent(read) {
            Ok(id) => {
                self.lookups.insert(id, name);
                Ok(())
            }
            Err(error) => {
                self.send(RenderMsg::Notice(format!("not sent: {}", error.message())))
                    .await
            }
        }
    }

    /// Applies a profile listing to a pending `/model NAME`.
    pub(super) async fn on_lookup(
        &mut self,
        name: &str,
        status: &IntentStatus,
    ) -> Result<(), Error> {
        let text = match status {
            IntentStatus::Completed(IntentReply::Profiles { profiles, .. }) => {
                match profiles.iter().find(|profile| profile.name == name) {
                    Some(profile) => {
                        self.next.profile = Some(*profile.id.id());
                        commands::next_text(&self.next)
                    }
                    None => format!("no profile named {name}"),
                }
            }
            IntentStatus::Failed(failure) => format!(
                "profiles could not be listed: {}",
                crate::error::intent_message(failure, Some(self.master))
            ),
            IntentStatus::Completed(
                IntentReply::Done
                | IntentReply::Project(..)
                | IntentReply::Session(..)
                | IntentReply::Profile(..)
                | IntentReply::Enqueued(..)
                | IntentReply::StopAccepted(..)
                | IntentReply::Projects(..)
                | IntentReply::SessionDefaults(..)
                | IntentReply::ModelServer(..)
                | IntentReply::ProjectEnvironment(..)
                | IntentReply::EnvironmentSource(..)
                | IntentReply::Sessions { .. }
                | IntentReply::SessionDetail(..)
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
                | IntentReply::InviteRevoked(..)
                | IntentReply::WorkItem(..),
            )
            | IntentStatus::Queued
            | IntentStatus::Uncertain
            | IntentStatus::Conflict(_) => return Ok(()),
        };
        self.send(RenderMsg::Notice(text)).await
    }

    /// Turns a queue panel key into a revision-checked edit.
    async fn queue_edit(&mut self, action: QueueAction) -> Result<(), Error> {
        let session = self.session;
        let edit = match action {
            QueueAction::Cancel { item, revision } => Mutation::CancelQueueItem {
                session,
                item,
                expected_revision: Some(revision),
            },
            QueueAction::Move { item, revision, to } => Mutation::MoveQueueItem {
                session,
                item,
                expected_revision: revision,
                to,
            },
            QueueAction::SetDelivery {
                item,
                revision,
                delivery,
            } => Mutation::SetQueueItemOptions {
                session,
                item,
                expected_revision: revision,
                delivery: Some(delivery),
                overrides: None,
            },
            _ => return Ok(()),
        };
        self.intent(Intent::Mutate(edit)).await
    }

    pub(super) async fn stop(&mut self) -> Result<(), Error> {
        let stop = Mutation::Stop {
            session: self.session,
            request: StopRequest::RunningTurn,
        };
        self.intent(Intent::Mutate(stop)).await
    }

    /// Refuses each waiting call of a script on its own; stops at the first one not sent.
    async fn deny_script(&mut self, approval: ApprovalId) -> Result<(), Error> {
        let snapshot = self.client.handle().snapshot();
        let waiting = snapshot
            .session(self.session)
            .map_or_else(Vec::new, |view| attention::script_approvals(view, approval));
        for approval in waiting {
            let deny = Mutation::RespondApproval {
                session: self.session,
                approval,
                decision: ApprovalDecision::Deny {
                    reason: String::new(),
                },
                remember: None,
            };
            match self.client.handle().intent(Intent::Mutate(deny)) {
                Ok(id) => {
                    self.pending.insert(id);
                    self.answers.insert(id);
                    self.denied_together.insert(id);
                }
                Err(error) => {
                    self.send(RenderMsg::Notice(format!("not sent: {}", error.message())))
                        .await?;
                    return self.reprompt().await;
                }
            }
        }
        Ok(())
    }

    /// Reads the diff of the focused approval, or its arguments when only a preview is held.
    pub(super) fn follow_args(&mut self, view: &SessionView) {
        let call = attention::focused(view, self.selected).map(|(_, _, call)| call);
        let wanted = call.and_then(|call| call.approval.as_ref()).map(|a| a.id);
        if self.args.as_ref().map(ArgsRead::approval) == wanted {
            return;
        }
        let chunk = self
            .client
            .handle()
            .snapshot()
            .connection(self.master)
            .and_then(|connection| connection.max_blob_chunk);
        self.args = None;
        if let Some((read, next)) = call.and_then(|call| ArgsRead::start(self.session, call, chunk))
        {
            self.args = Some(read);
            self.send_args_read(next);
        }
    }

    /// Sends the next read; one that cannot be sent makes way for the one after it.
    fn send_args_read(&mut self, mut next: Option<ReadRequest>) {
        while let (Some(request), Some(read)) = (next.take(), &mut self.args) {
            match self.client.handle().intent(Intent::Read(request)) {
                Ok(id) => read.sent(id),
                Err(_) => next = read.fail(),
            }
        }
    }

    /// Takes the answer to the approval read in flight, if `id` is it.
    pub(super) fn on_args(&mut self, id: IntentId, status: &IntentStatus) {
        let Some(read) = self.args.as_mut().filter(|read| read.waits_for(id)) else {
            return;
        };
        let next = read.settle(status);
        self.send_args_read(next);
    }

    /// Gives up on an approval read whose answer may have been missed.
    pub(super) fn missed_args(&mut self) {
        let next = self.args.as_mut().and_then(ArgsRead::missed);
        self.send_args_read(next);
    }

    async fn respond(
        &mut self,
        approval: ApprovalId,
        decision: ApprovalDecision,
        remember: Option<AllowRule>,
    ) -> Result<(), Error> {
        let respond = Mutation::RespondApproval {
            session: self.session,
            approval,
            decision,
            remember,
        };
        match self.client.handle().intent(Intent::Mutate(respond)) {
            Ok(id) => {
                self.pending.insert(id);
                self.answers.insert(id);
                Ok(())
            }
            Err(error) => {
                self.send(RenderMsg::Notice(format!("not sent: {}", error.message())))
                    .await?;
                self.reprompt().await
            }
        }
    }

    /// Drops the answered prompt so the next paint asks again if still pending.
    pub(super) async fn reprompt(&mut self) -> Result<(), Error> {
        self.send(RenderMsg::Approval(None)).await
    }

    pub(super) async fn intent(&mut self, intent: Intent) -> Result<(), Error> {
        match self.client.handle().intent(intent) {
            Ok(id) => {
                self.pending.insert(id);
                Ok(())
            }
            Err(error) => {
                self.send(RenderMsg::Notice(format!("not sent: {}", error.message())))
                    .await
            }
        }
    }
}
