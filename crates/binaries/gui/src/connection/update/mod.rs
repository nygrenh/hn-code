//! Masters pane updates: user actions become intents, runtime calls or store writes.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::view::{Intent, Mutation, ReadRequest};
use iced::Task;

use crate::app::{App, Link, Message};

use crate::errors::with_reason;

use super::{ConnMsg, Detail, RemoveAsk, Request, Toggle, entries};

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
                if c.pairing == Some(master) {
                    c.pairing = None;
                }
            }
            ConnMsg::CredentialSaveFailed(master, reason) => {
                if c.pairing == Some(master) {
                    c.pairing = None;
                }
                let text = with_reason(
                    "The connection could not be saved on this computer",
                    &reason,
                );
                c.fail(format!(
                    "{text} Fix that, then paste a new connection link."
                ));
                self.notice = Some(text);
            }
            ConnMsg::ConnectGo => return self.connect_go(),
            ConnMsg::ConnectMode(mode) => {
                c.add.mode = mode;
                c.add.attempted = false;
                if mode == super::ConnectMode::Remote {
                    return iced::widget::operation::focus("connect-link");
                }
            }
            ConnMsg::ToggleReveal => c.add.reveal = !c.add.reveal,
            ConnMsg::Device(message) => return self.device_update(message),
            ConnMsg::LocalStarted(result) => return self.local_master_started(result),
            ConnMsg::LocalDo(master, action) => return self.local_do(master, action),
            ConnMsg::LocalRefresh(master) => return self.local_refresh_for(master),
            ConnMsg::LocalDone(action, result) => return self.local_done(action, result),
            ConnMsg::OpenLog => return self.open_log_folder(),
            ConnMsg::LogOpened(result) => self.log_opened(result),
            ConnMsg::Open => c.open = true,
            ConnMsg::ConnectDevice => {
                self.device_open();
                return crate::wizard::focus_first();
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
                return self.local_refresh_for(master);
            }
            ConnMsg::Select(master) => {
                self.select(master);
                return self.local_refresh_for(master);
            }
            ConnMsg::AddOpen => {
                c.open = true;
                c.add.open = true;
                if !c.masters.is_empty() {
                    c.add.mode = super::ConnectMode::Remote;
                }
            }
            ConnMsg::AddCancel => {
                c.add = super::AddForm::default();
            }
            ConnMsg::InviteText(text) => {
                c.add.uri = text;
                self.onboarding.flow.touch();
            }
            ConnMsg::LabelText(text) => {
                c.add.label = text;
                self.onboarding.flow.touch();
            }
            ConnMsg::DeviceNameText(text) => c.add.device_name = text,
            ConnMsg::Added(Ok(_)) => {}
            ConnMsg::Added(Err(reason)) => {
                c.pairing = None;
                c.fail(with_reason("The master was not added", &reason));
            }
            ConnMsg::Connect(master) => self.plain_intent(Intent::Connect(master)),
            ConnMsg::Disconnect(master) => self.plain_intent(Intent::Disconnect(master)),
            ConnMsg::AutoConnect(master, on) => return self.set_auto_connect(master, on),
            ConnMsg::AutoConnectSaved(master, Ok(on)) => {
                c.auto_connect.insert(master, Toggle { on, saving: false });
                let when = if on { "connects" } else { "stays offline" };
                let label = c.label(master);
                c.ok(format!("{label} {when} when hn-code starts"));
            }
            ConnMsg::AutoConnectSaved(master, Err(reason)) => {
                c.auto_connect.remove(&master);
                c.fail(with_reason("The setting was not saved", &reason));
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
            other => self.detail_update(other),
        }
        Task::none()
    }

    fn detail_update(&mut self, message: ConnMsg) {
        let Some(master) = self.connection.selected() else {
            return;
        };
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
            ConnMsg::RevokeInvite(invite) => {
                let revoke = Mutation::RevokeInvite { master, invite };
                self.track(Intent::Mutate(revoke), Request::RevokeInvite(master));
            }
            _ => {}
        }
    }

    /// Re-reads the masters from the runtime's latest snapshot.
    pub(crate) fn refresh_masters(&mut self) {
        if let Link::Live(live) = &self.link {
            self.connection.masters = entries::entries(&live.handle().snapshot());
        }
    }

    pub(in crate::connection) fn select(&mut self, master: MasterId) {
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
                .fail(format!("A device name is 1 to {MAX_LABEL} characters."));
            return;
        }
        let rename = Mutation::RenameDevice {
            master,
            device,
            name,
        };
        self.track(Intent::Mutate(rename), Request::Rename(master));
    }

    /// Asks the master for a connection link; false when nothing was sent.
    pub(in crate::connection) fn create_invite(&mut self, master: MasterId) -> bool {
        if self.connection.invite_request.is_some()
            || self
                .model
                .pending_for(client_state::view::Target::Invites(master))
                .is_some()
        {
            return false;
        }
        let Some(detail) = self.connection.detail_of(master) else {
            return false;
        };
        let label = detail.invite_label.trim().to_owned();
        if label.len() > MAX_LABEL {
            self.connection
                .fail(format!("A name is at most {MAX_LABEL} bytes"));
            return false;
        }
        let ttl_s = detail.ttl_minutes.clamp(1, 15) * 60;
        detail.created = None;
        detail.revealed = false;
        let create = Mutation::CreateInvite {
            master,
            label,
            ttl_s,
        };
        self.track(Intent::Mutate(create), Request::CreateInvite(master))
    }

    /// Submits an intent nobody waits on; a refusal becomes the status.
    pub(super) fn plain_intent(&mut self, intent: Intent) {
        let Some(sink) = &self.sink else {
            self.connection
                .fail("hn-code is not connected to its background service. Restart hn-code.");
            return;
        };
        if let Err(error) = sink.submit(intent) {
            self.connection
                .fail(with_reason("The request was not sent", &error.to_string()));
        }
    }

    /// Submits a connection action and binds replies for the active flow.
    pub(crate) fn track(&mut self, intent: Intent, request: Request) -> bool {
        let Some(sink) = &self.sink else {
            self.connection
                .fail("hn-code is not connected to its background service. Restart hn-code.");
            return false;
        };
        match sink.submit(intent) {
            Ok(id) => {
                match request {
                    Request::Pair(master) => self.connection.pair_request = Some((id, master)),
                    Request::RevokeSelf(master) => self.connection.revoke_self = Some((id, master)),
                    Request::CreateInvite(master) => {
                        self.connection.invite_request = Some((id, master))
                    }
                    Request::Devices(_)
                    | Request::Invites(_)
                    | Request::Rename(_)
                    | Request::RevokeDevice(_)
                    | Request::RevokeInvite(_) => {}
                }
                true
            }
            Err(error) => {
                self.connection
                    .fail(with_reason("The request was not sent", &error.to_string()));
                false
            }
        }
    }
}
