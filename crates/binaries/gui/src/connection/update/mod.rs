//! Masters pane updates: user actions become intents, runtime calls or store writes.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::view::{Intent, Mutation, ReadRequest};
use iced::Task;

use crate::app::{App, Link, Message};

use super::{ConnMsg, Detail, MAX_REQUESTS, RemoveAsk, Request, Toggle, entries};

pub(crate) use events::Routed;

mod events;
mod tasks;

/// Longest device or invite label, in bytes.
const MAX_LABEL: usize = 64;

pub(super) fn msg(m: ConnMsg) -> Message {
    Message::Connection(m)
}

impl App {
    /// Applies one masters pane event.
    pub(crate) fn connection_update(&mut self, message: ConnMsg) -> Task<Message> {
        let c = &mut self.connection;
        match message {
            ConnMsg::CredentialSaved(master) => {
                if c.pairing != Some(master) {
                    return Task::none();
                }
                c.pairing = None;
                if std::mem::take(&mut c.setup) {
                    c.open = false;
                    self.profiles = Some(crate::profiles::ProfileForm {
                        master: Some(master),
                        first_session: true,
                        step: Some(crate::profiles::SetupStep::Provider),
                        ..Default::default()
                    });
                }
            }
            ConnMsg::CredentialSaveFailed(master, reason) => {
                self.notice = Some(format!("Connection could not be saved: {reason}"));
                if c.setup && c.pairing == Some(master) {
                    c.pairing = None;
                    c.fail(format!("Connection could not be saved: {reason}; fix local storage and paste a new connection link to pair again"));
                }
            }
            ConnMsg::SetupConnect if c.starting_local || c.pairing.is_some() => {}
            ConnMsg::SetupConnect => {
                c.add.open = true;
            }
            ConnMsg::StartLocal => return self.start_local_master(),
            ConnMsg::LocalStarted(result) => return self.local_master_started(result),
            ConnMsg::Open => c.open = true,
            ConnMsg::ConnectDevice => {
                c.open = true;
                c.add.open = false;
                let master = c.masters.iter().find(|m| m.ready()).map(|m| m.id);
                if let Some(master) = master {
                    self.select(master);
                    if let Some(detail) = &mut self.connection.detail {
                        detail.created = None;
                        detail.revealed = false;
                        detail.invite_review = false;
                    }
                } else {
                    self.connection
                        .fail("Connect a master, then select it to create a new device link");
                }
            }
            ConnMsg::Close => {
                c.open = false;
                c.add = super::AddForm::default();
                // The new invite's code is not kept once the pane is gone.
                if let Some(detail) = &mut c.detail {
                    detail.created = None;
                    detail.revealed = false;
                }
            }
            ConnMsg::Show(master) => {
                self.connection.open = true;
                self.select(master);
            }
            ConnMsg::Select(master) => self.select(master),
            ConnMsg::AddOpen => {
                c.open = true;
                c.add.open = true;
            }
            ConnMsg::AddCancel => {
                c.add.open = false;
                drop(c.add.uri.take());
            }
            ConnMsg::InviteText(text) => c.add.uri = text,
            ConnMsg::LabelText(text) => c.add.label = text,
            ConnMsg::DeviceNameText(text) => c.add.device_name = text,
            ConnMsg::SubmitInvite => return self.submit_invite(),
            ConnMsg::Added(Ok(_)) => {}
            ConnMsg::Added(Err(reason)) => {
                c.pairing = None;
                c.fail(format!("The master was not added: {reason}"));
            }
            ConnMsg::Connect(master) => self.plain_intent(Intent::Connect(master)),
            ConnMsg::Disconnect(master) => self.plain_intent(Intent::Disconnect(master)),
            ConnMsg::AutoConnect(master, on) => return self.set_auto_connect(master, on),
            ConnMsg::AutoConnectSaved(master, Ok(on)) => {
                c.auto_connect.insert(master, Toggle { on, saving: false });
                let when = if on { "connects" } else { "stays offline" };
                let label = c.label(master);
                c.ok(format!("{label} {when} when Tau starts"));
            }
            ConnMsg::AutoConnectSaved(master, Err(reason)) => {
                c.auto_connect.remove(&master);
                c.fail(format!("Auto-connect was not saved: {reason}"));
            }
            ConnMsg::RemoveAsk(master) => {
                c.remove = Some(RemoveAsk {
                    master,
                    revoke: false,
                });
            }
            ConnMsg::RemoveRevoke(on) => {
                if let Some(ask) = &mut c.remove {
                    ask.revoke = on;
                }
            }
            ConnMsg::RemoveCancel => c.remove = None,
            ConnMsg::RemoveConfirm => return self.confirm_remove(),
            ConnMsg::Removed(master, result) => self.removed(master, result),
            ConnMsg::DismissStatus => c.status = None,
            ConnMsg::CopyLink => return self.copy_invite_link(),
            other => self.detail_update(other),
        }
        Task::none()
    }

    fn detail_update(&mut self, message: ConnMsg) {
        let Some(master) = self.connection.selected() else {
            return;
        };
        if self
            .connection
            .requests
            .values()
            .any(|request| *request == Request::CreateInvite(master))
            && matches!(
                message,
                ConnMsg::InviteLabel(_)
                    | ConnMsg::InviteTtl(_)
                    | ConnMsg::ReviewInvite
                    | ConnMsg::BackInvite
                    | ConnMsg::CreateInvite
            )
        {
            return;
        }
        let Some(detail) = self.connection.detail.as_mut() else {
            return;
        };
        match message {
            ConnMsg::Refresh => self.request_lists(master),
            ConnMsg::RenameStart(device) => {
                let name = detail
                    .devices
                    .iter()
                    .flatten()
                    .find(|row| row.id == device)
                    .map(|row| row.name.clone())
                    .unwrap_or_default();
                detail.rename = Some((device, name));
            }
            ConnMsg::RenameText(text) => {
                if let Some((_, name)) = &mut detail.rename {
                    *name = text;
                }
            }
            ConnMsg::RenameCancel => detail.rename = None,
            ConnMsg::RenameSubmit => self.rename_device(master),
            ConnMsg::RevokeAsk(device) => detail.confirm_revoke = Some(device),
            ConnMsg::RevokeCancel => detail.confirm_revoke = None,
            ConnMsg::RevokeConfirm => {
                if let Some(device) = detail.confirm_revoke.take() {
                    let revoke = Mutation::RevokeDevice { master, device };
                    self.track(Intent::Mutate(revoke), Request::RevokeDevice(master));
                }
            }
            ConnMsg::InviteLabel(text) => {
                detail.invite_review = false;
                detail.invite_label = text;
            }
            ConnMsg::ReviewInvite => detail.invite_review = true,
            ConnMsg::BackInvite => detail.invite_review = false,
            ConnMsg::InviteTtl(minutes) => {
                detail.invite_review = false;
                detail.ttl_minutes = minutes;
            }
            ConnMsg::CreateInvite => self.create_invite(master),
            ConnMsg::RevealLink => detail.revealed = true,
            ConnMsg::DismissCreated => {
                detail.created = None;
                detail.revealed = false;
            }
            ConnMsg::RevokeInvite(invite) => {
                let revoke = Mutation::RevokeInvite { master, invite };
                self.track(Intent::Mutate(revoke), Request::RevokeInvite(master));
            }
            _ => {}
        }
    }

    /// The copy button's clipboard write; only an explicit press reaches here.
    fn copy_invite_link(&mut self) -> Task<Message> {
        let link = self
            .connection
            .detail
            .as_ref()
            .and_then(|detail| detail.created.as_ref())
            .map(|created| created.link.expose().to_owned());
        match link {
            Some(link) => {
                self.connection.ok("Invite link copied");
                iced::clipboard::write(link)
            }
            None => Task::none(),
        }
    }

    /// Re-reads the masters from the runtime's latest snapshot.
    pub(crate) fn refresh_masters(&mut self) {
        if let Link::Live(live) = &self.link {
            self.connection.masters = entries::entries(&live.handle().snapshot());
        }
    }

    fn select(&mut self, master: MasterId) {
        if self.connection.selected() == Some(master) {
            return;
        }
        self.connection.detail = Some(Detail::new(master));
        if self.connection.entry(master).is_some_and(|e| e.ready()) {
            self.request_lists(master);
        }
    }

    /// Asks for the selected master's devices and invites.
    pub(super) fn request_lists(&mut self, master: MasterId) {
        self.track(
            Intent::Read(ReadRequest::ListDevices(master)),
            Request::Devices(master),
        );
        self.track(
            Intent::Read(ReadRequest::ListInvites(master)),
            Request::Invites(master),
        );
    }

    fn rename_device(&mut self, master: MasterId) {
        let Some(detail) = self.connection.detail_of(master) else {
            return;
        };
        let Some((device, name)) = detail.rename.take() else {
            return;
        };
        let name = name.trim().to_owned();
        if name.is_empty() || name.len() > MAX_LABEL {
            detail.rename = Some((device, name));
            self.connection
                .fail(format!("A device name is 1 to {MAX_LABEL} bytes"));
            return;
        }
        let rename = Mutation::RenameDevice {
            master,
            device,
            name,
        };
        self.track(Intent::Mutate(rename), Request::Rename(master));
    }

    fn create_invite(&mut self, master: MasterId) {
        if self
            .connection
            .requests
            .values()
            .any(|request| *request == Request::CreateInvite(master))
        {
            return;
        }
        let Some(detail) = self.connection.detail_of(master) else {
            return;
        };
        let label = detail.invite_label.trim().to_owned();
        if label.len() > MAX_LABEL {
            self.connection
                .fail(format!("An invite label is at most {MAX_LABEL} bytes"));
            return;
        }
        let ttl_s = detail.ttl_minutes.clamp(1, 15) * 60;
        detail.invite_review = false;
        detail.created = None;
        detail.revealed = false;
        let create = Mutation::CreateInvite {
            master,
            label,
            ttl_s,
        };
        self.track(Intent::Mutate(create), Request::CreateInvite(master));
    }

    /// Submits an intent nobody waits on; a refusal becomes the status.
    fn plain_intent(&mut self, intent: Intent) {
        let Some(sink) = &self.sink else {
            self.connection.fail("The client is not running");
            return;
        };
        if let Err(error) = sink.submit(intent) {
            self.connection.fail(error.to_string());
        }
    }

    /// Submits `intent` and tracks its outcome; false when it was refused.
    pub(super) fn track(&mut self, intent: Intent, request: Request) -> bool {
        let Some(sink) = &self.sink else {
            self.connection.fail("The client is not running");
            return false;
        };
        match sink.submit(intent) {
            Ok(id) => {
                let requests = &mut self.connection.requests;
                requests.insert(id, request);
                while requests.len() > MAX_REQUESTS {
                    let _forgotten = requests.pop_first();
                }
                true
            }
            Err(error) => {
                self.connection.fail(error.to_string());
                false
            }
        }
    }
}
