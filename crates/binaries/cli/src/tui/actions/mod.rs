//! What the event loop does with the render thread's events and the
//! composer's slash commands: every action becomes a runtime intent.
use crate::prelude::*;

use client_state::re_exports::ApprovalId;
use client_state::view::{
    AllowRule, ApprovalDecision, Delivery, Intent, IntentReply, IntentStatus, Mutation,
    ReadRequest, StopRequest,
};
use tui_inline::QueueAction;

use super::Ui;
use super::commands::{self, ModelChoice, Slash};
use super::render::{RenderMsg, UiEvent};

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
            UiEvent::Stop => self.stop().await?,
            UiEvent::Queue(action) => self.queue_edit(action).await?,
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
                | IntentReply::Sessions { .. }
                | IntentReply::SessionDetail(..)
                | IntentReply::MasterInfo(..)
                | IntentReply::Models(..)
                | IntentReply::LocalModels(..)
                | IntentReply::ProbedLocalModels(..)
                | IntentReply::BlobChunk(..)
                | IntentReply::ApprovalResponded(..)
                | IntentReply::QueueItemEdited(..)
                | IntentReply::SessionDeleted(..)
                | IntentReply::Queue { .. }
                | IntentReply::Approvals(..)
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

    async fn intent(&mut self, intent: Intent) -> Result<(), Error> {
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
