//! Client events the masters pane owns: its replies, pairing and phase changes.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::view::{ClientEvent, IntentId, IntentReply, IntentStatus, MasterPhase};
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
            ClientEvent::Intent { id, status } if self.connection.requests.contains_key(&id) => {
                Routed::Handled(self.request_status(id, status))
            }
            ClientEvent::Paired {
                master,
                device_name,
                ..
            } => {
                let label = self.connection.label(master);
                if !self.connection.setup && self.connection.pairing == Some(master) {
                    self.connection.pairing = None;
                }
                self.connection.ok(format!(
                    "Paired with {label} as {device_name}; saving connection…"
                ));
                self.connection.open = true;
                Routed::Handled(Task::done(super::msg(super::ConnMsg::Select(master))))
            }
            ClientEvent::PairingFailed { master, failure } => {
                if self.connection.pairing == Some(master) {
                    self.connection.pairing = None;
                }
                let label = self.connection.label(master);
                self.connection.fail(format!(
                    "{label} refused the invite: {}; ask for a new one",
                    failure.message
                ));
                Routed::Handled(Task::none())
            }
            ClientEvent::PairingRequired { master } => {
                let label = self.connection.label(master);
                self.notice = Some(format!(
                    "{label} does not know this device; pair again from Masters"
                ));
                Routed::Handled(Task::none())
            }
            ClientEvent::Connection { master, phase } => {
                self.phase_changed(master, phase);
                Routed::Pass(Box::new(ClientEvent::Connection { master, phase }))
            }
            other => Routed::Pass(Box::new(other)),
        }
    }

    fn phase_changed(&mut self, master: MasterId, phase: MasterPhase) {
        if phase.is_terminal() && self.connection.pairing == Some(master) {
            self.connection.pairing = None;
            let label = self.connection.label(master);
            let why = crate::model::phase_text(phase);
            self.connection
                .fail(format!("Pairing with {label} stopped: {why}"));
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

    fn request_status(&mut self, id: IntentId, status: IntentStatus) -> Task<Message> {
        let reply = match status {
            IntentStatus::Completed(reply) => reply,
            IntentStatus::Failed(failure) => {
                if let Some(request) = self.connection.requests.remove(&id) {
                    self.request_failed(request, &requests::failure_text(request, &failure));
                }
                return Task::none();
            }
            IntentStatus::Conflict(rpc) => {
                if let Some(request) = self.connection.requests.remove(&id) {
                    let failure = client_state::view::IntentFailure::Conflict(rpc);
                    self.request_failed(request, &requests::failure_text(request, &failure));
                }
                return Task::none();
            }
            _ => return Task::none(),
        };
        let Some(request) = self.connection.requests.remove(&id) else {
            return Task::none();
        };
        self.request_done(request, reply)
    }

    fn request_failed(&mut self, request: Request, text: &str) {
        match request {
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
        self.connection.fail(text);
    }

    fn request_done(&mut self, request: Request, reply: IntentReply) -> Task<Message> {
        let master = request.master();
        let c = &mut self.connection;
        match (request, reply) {
            (Request::Devices(_), IntentReply::Devices(rows)) => {
                if let Some(detail) = c.detail_of(master) {
                    detail.devices = Some(rows);
                }
            }
            (Request::Invites(_), IntentReply::Invites(rows)) => {
                if let Some(detail) = c.detail_of(master) {
                    detail.invites = Some(rows);
                }
            }
            (Request::Rename(_) | Request::RevokeDevice(_), IntentReply::Device(row, _)) => {
                let text = if row.revoked_at.is_some() {
                    format!("Revoked {}", row.name)
                } else {
                    format!("Renamed the device to {}", row.name)
                };
                if let Some(detail) = c.detail_of(master)
                    && let Some(rows) = &mut detail.devices
                    && let Some(slot) = rows.iter_mut().find(|slot| slot.id == row.id)
                {
                    *slot = *row;
                }
                c.ok(text);
            }
            (Request::RevokeSelf(_), IntentReply::Device(..)) => {
                return self.remove_master(master);
            }
            (Request::CreateInvite(_), IntentReply::InviteCreated(created)) => {
                if c.open
                    && let Some(detail) = c.detail_of(master)
                {
                    detail.created = Some((*created).into());
                    detail.revealed = false;
                }
                c.ok("Invite created; it works once, until it expires");
                self.refresh_invites(master);
            }
            (Request::RevokeInvite(_), IntentReply::InviteRevoked(invite, _)) => {
                c.ok(format!("Revoked invite {invite}"));
                self.refresh_invites(master);
            }
            (Request::Pair(_), _) => {}
            (request, _) => {
                tracing::warn!(?request, "unexpected reply kind");
                c.fail("The master sent an unexpected reply");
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
