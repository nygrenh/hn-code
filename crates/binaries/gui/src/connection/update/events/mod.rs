//! Client events the masters pane owns: its replies, pairing and phase changes.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::view::{
    ClientEvent, Intent, IntentAction, IntentId, IntentReply, IntentStatus, MasterPhase,
    MutationKind, ReadRequest, Target,
};
use iced::Task;

use crate::app::{App, Message};

use super::super::{Request, requests};

/// Whether the pane consumed a client event.
pub(crate) enum Routed {
    /// Handled here; run the task.
    Handled(Task<Message>),
    /// Not the pane's; the shell handles it as before.
    Pass(Box<ClientEvent>),
}

impl App {
    /// Offers a client event to the masters pane first.
    pub(crate) fn connection_event(&mut self, event: ClientEvent) -> Routed {
        match event {
            ClientEvent::Intent { id, status, action } => {
                match self.connection_request(id, action.as_deref()) {
                    Some(request) => Routed::Handled(self.request_status(id, request, status)),
                    None => Routed::Pass(Box::new(ClientEvent::Intent { id, status, action })),
                }
            }
            ClientEvent::Paired {
                master,
                device_name,
                ..
            } => {
                let label = self.connection.label(master);
                if self.connection.pairing == Some(master) {
                    self.connection.pairing = None;
                    let origin = self.connection.pair_form.take();
                    if origin.is_some() && origin == self.layers.add_draft_id() {
                        if self.layers.connect_form().is_some() {
                            self.layers.set_connect_form(None);
                        } else if let Some(add) = self.layers.add_draft_mut() {
                            *add = super::super::AddForm::default();
                        }
                    }
                }
                let place = super::super::master_place(&label);
                self.connection
                    .ok(format!("Connected to {place} as {device_name}."));
                self.onboarding_paired(master);
                if !self.onboarding_visible() {
                    self.layers.set_masters(true);
                }
                Routed::Handled(Task::done(super::msg(super::ConnMsg::Select(master))))
            }
            ClientEvent::PairingFailed { master, failure } => {
                if self.connection.pairing == Some(master) {
                    self.connection.pairing = None;
                }
                let label = self.connection.label(master);
                let mut text = format!(
                    "{} did not accept the connection. {}",
                    super::super::master_subject(&label),
                    crate::errors::human_pairing(&failure)
                );
                if self.connection.pairing_mode == Some(super::super::ConnectMode::Local) {
                    text.push_str(" Choose Start master and connect to try again.");
                }
                self.connection.fail(text);
                Routed::Handled(Task::none())
            }
            ClientEvent::PairingRequired { master } => {
                self.notice(
                    crate::app::Severity::Warning,
                    crate::app::Cause::Client(Box::new(ClientEvent::PairingRequired { master })),
                    Some(master),
                );
                Routed::Handled(Task::none())
            }
            ClientEvent::Connection { master, phase } => {
                self.phase_changed(master, phase);
                Routed::Pass(Box::new(ClientEvent::Connection { master, phase }))
            }
            other @ (ClientEvent::OutboxVolatile { .. }
            | ClientEvent::CacheLoaded { .. }
            | ClientEvent::SessionListChanged { .. }
            | ClientEvent::Session { .. }
            | ClientEvent::IntegrityFailed { .. }
            | ClientEvent::UpgradeRequired { .. }
            | ClientEvent::UpgradeRequiredByFrame { .. }
            | ClientEvent::SessionGone { .. }
            | ClientEvent::Protocol { .. }
            | ClientEvent::Attention { .. }
            | ClientEvent::Notify(_)
            | ClientEvent::QueueChanged { .. }) => Routed::Pass(Box::new(other)),
        }
    }

    fn phase_changed(&mut self, master: MasterId, phase: MasterPhase) {
        if phase.is_terminal() && self.connection.pairing == Some(master) {
            self.connection.pairing = None;
            let label = self.connection.label(master);
            let why = crate::model::phase_text(phase);
            self.connection
                .fail(format!("Connecting to {label} stopped: {why}."));
        }
        let unloaded = self
            .connection
            .detail
            .as_ref()
            .is_some_and(|detail| detail.master == master && detail.devices.is_none());
        if phase == MasterPhase::Ready && unloaded {
            self.request_lists(master);
        }
    }

    fn connection_request(&self, id: IntentId, action: Option<&IntentAction>) -> Option<Request> {
        let c = &self.connection;
        for (binding, request) in [
            (c.pair_request, Request::Pair as fn(MasterId) -> Request),
            (c.revoke_self, Request::RevokeSelf),
            (c.invite_request, Request::CreateInvite),
        ] {
            if let Some((sent, master)) = binding
                && sent == id
            {
                return Some(request(master));
            }
        }
        let action = action?;
        match (action.kind, action.target) {
            (MutationKind::RenameDevice, Target::Device(device)) => {
                Some(Request::Rename(device.master()))
            }
            (MutationKind::RevokeDevice, Target::Device(device)) => {
                Some(Request::RevokeDevice(device.master()))
            }
            (MutationKind::RevokeInvite, Target::Invite(invite)) => {
                Some(Request::RevokeInvite(invite.master()))
            }
            (
                MutationKind::RegisterProject
                | MutationKind::UpdateProject
                | MutationKind::ArchiveProject
                | MutationKind::UnarchiveProject
                | MutationKind::CreateSession
                | MutationKind::RenameSession
                | MutationKind::ArchiveSession
                | MutationKind::UnarchiveSession
                | MutationKind::DeleteSession
                | MutationKind::SendTurn
                | MutationKind::Regenerate
                | MutationKind::EditAndResend
                | MutationKind::Retry
                | MutationKind::SetActiveBranch
                | MutationKind::SetPolicy
                | MutationKind::GenerateTitle
                | MutationKind::MoveQueueItem
                | MutationKind::ReplaceQueueItem
                | MutationKind::SetQueueItemOptions
                | MutationKind::CancelQueueItem
                | MutationKind::Stop
                | MutationKind::AddProfile
                | MutationKind::UpdateProfile
                | MutationKind::SetProfileSecret
                | MutationKind::RespondApproval
                | MutationKind::Execute
                | MutationKind::Commit
                | MutationKind::Apply
                | MutationKind::CreateInvite
                | MutationKind::RenameDevice
                | MutationKind::RevokeDevice
                | MutationKind::RevokeInvite,
                _,
            ) => None,
        }
    }

    fn request_status(
        &mut self,
        id: IntentId,
        request: Request,
        status: IntentStatus,
    ) -> Task<Message> {
        if matches!(status, IntentStatus::Queued | IntentStatus::Uncertain) {
            return Task::none();
        }
        let c = &mut self.connection;
        for binding in [
            &mut c.pair_request,
            &mut c.revoke_self,
            &mut c.invite_request,
        ] {
            binding.take_if(|(sent, _)| *sent == id);
        }
        match status {
            IntentStatus::Completed(reply) => self.request_done(request, reply),
            IntentStatus::Failed(failure) => {
                self.request_failed(request, failure);
                Task::none()
            }
            IntentStatus::Conflict(problem) => {
                let failure = client_state::view::IntentFailure::Conflict(problem);
                self.request_failed(request, failure);
                Task::none()
            }
            IntentStatus::Queued | IntentStatus::Uncertain => Task::none(),
        }
    }

    pub(crate) fn connection_snapshot(&mut self) {
        let Some(detail) = &mut self.connection.detail else {
            return;
        };
        let master = detail.master;
        if let Some(IntentReply::Devices(rows)) = self
            .model
            .remote(&ReadRequest::ListDevices(master))
            .value
            .as_deref()
        {
            detail.devices = Some(rows.clone());
        }
        if let Some(IntentReply::Invites(rows)) = self
            .model
            .remote(&ReadRequest::ListInvites(master))
            .value
            .as_deref()
        {
            detail.invites = Some(rows.clone());
        }
        self.device_check();
    }

    fn request_failed(&mut self, request: Request, failure: client_state::view::IntentFailure) {
        match request {
            Request::CreateInvite(_) => {
                let origin = self.connection.invite_form.take();
                if origin.is_some() && origin == self.layers.device_id() {
                    self.device_failed(crate::wizard::PhaseFailure::Request(
                        failure.clone(),
                        crate::wizard::Recovery::Normal,
                    ));
                }
            }
            Request::Pair(master) | Request::RevokeSelf(master) => {
                if self.connection.pairing == Some(master) {
                    self.connection.pairing = None;
                }
                if self.connection.removing == Some(master) {
                    self.connection.removing = None;
                }
            }
            _ => {}
        }
        self.connection
            .fail(requests::failure_text(request, &failure));
    }

    fn request_done(&mut self, request: Request, reply: IntentReply) -> Task<Message> {
        let master = request.master();
        let c = &mut self.connection;
        match (request, reply) {
            (Request::Rename(_) | Request::RevokeDevice(_), IntentReply::Device(row, _)) => {
                let text = if row.revoked_at.is_some() {
                    format!("Revoked {}.", row.name)
                } else {
                    format!("Renamed the device to {}.", row.name)
                };
                if let Some(detail) = c.detail_of(master)
                    && let Some(rows) = &mut detail.devices
                    && let Some(slot) = rows.iter_mut().find(|slot| slot.id == row.id)
                {
                    *slot = *row;
                }
                c.ok(text);
                self.track(
                    Intent::Read(ReadRequest::ListDevices(master)),
                    Request::Devices(master),
                );
            }
            (Request::RevokeSelf(_), IntentReply::Device(..)) => {
                return self.remove_master(master);
            }
            (Request::CreateInvite(_), IntentReply::InviteCreated(created)) => {
                if let Some(origin) = c.invite_form.take()
                    && self.layers.device_id() == Some(origin)
                {
                    c.ok("Connection link created. It works once, until it expires.");
                    self.device_created(origin, (*created).into());
                }
                self.refresh_invites(master);
            }
            (Request::RevokeInvite(_), IntentReply::InviteRevoked(..)) => {
                c.ok("Connection link revoked.");
                self.refresh_invites(master);
            }
            (Request::Pair(_), reply) => drop(reply),
            (
                request,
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
                | IntentReply::MasterInfo(..)
                | IntentReply::Models(..)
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
            ) => {
                tracing::warn!(?request, "unexpected reply kind");
                c.fail("The master answered in a way this version of hn-code does not understand.");
            }
        }
        Task::none()
    }

    fn refresh_invites(&mut self, master: MasterId) {
        if self.connection.selected() == Some(master) {
            self.track(
                client_state::view::Intent::Read(client_state::view::ReadRequest::ListInvites(
                    master,
                )),
                Request::Invites(master),
            );
        }
    }
}
