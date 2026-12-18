//! Masters pane updates: user actions become intents, runtime calls or store writes.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::view::{Intent, Mutation, ReadRequest};
use iced::Task;

use crate::app::{App, Link, Message};

use std::sync::Arc;

use super::status::{Operation, Status};

use super::{ConnMsg, Detail, RemoveAsk, Request, Toggle, entries};

pub(crate) use events::Routed;

mod events;
mod tasks;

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
            ConnMsg::CredentialSaveFailed(master) => {
                if c.pairing == Some(master) {
                    c.pairing = None;
                }
                c.feedback(Status::CredentialStore);
                self.notice(
                    crate::app::Severity::Error,
                    crate::app::Cause::CredentialStore,
                    Some(master),
                );
            }
            ConnMsg::DeviceName(message) => return self.device_name_update(message),
            ConnMsg::ConnectGo => return self.connect_go(),
            ConnMsg::ConnectMode(mode) => {
                if let Some(add) = self.layers.add_draft_mut() {
                    add.values_mut().mode = mode;
                    add.attempted = false;
                }
                if mode == super::ConnectMode::Remote {
                    return iced::widget::operation::focus("connect-link");
                }
            }
            ConnMsg::ToggleReveal => {
                if let Some(add) = self.layers.add_draft_mut() {
                    add.reveal = !add.reveal;
                }
            }
            ConnMsg::Device(message) => return self.device_update(message),
            ConnMsg::LocalStarted(result) => return self.local_master_started(result),
            ConnMsg::LocalDo(master, action) => return self.local_do(master, action),
            ConnMsg::LocalRefresh(master) => return self.local_refresh_for(master),
            ConnMsg::LocalDone(action, result) => return self.local_done(action, result),
            ConnMsg::Autostarted(result) => return self.autostarted(result),
            ConnMsg::OpenLog => return self.open_log_folder(),
            ConnMsg::LogOpened(result) => self.log_opened(result),
            ConnMsg::Open => self.layers.set_masters(true),
            ConnMsg::ConnectDevice => {
                self.device_open();
                return crate::wizard::focus_first();
            }
            ConnMsg::Close => self.layers.set_masters(false),
            ConnMsg::Show(master) => {
                self.layers.set_masters(true);
                self.select(master);
                return self.local_refresh_for(master);
            }
            ConnMsg::Select(master) => {
                self.select(master);
                return self.local_refresh_for(master);
            }
            ConnMsg::AddOpen => {
                self.layers.set_masters(true);
                if self.layers.connect_form().is_none() {
                    let mode = if c.masters.is_empty() {
                        super::ConnectMode::Local
                    } else {
                        super::ConnectMode::Remote
                    };
                    self.layers
                        .set_connect_form(Some(super::AddForm::new(mode)));
                }
            }
            ConnMsg::AddCancel => self.layers.set_connect_form(None),
            ConnMsg::InviteText(text) => {
                if let Some(add) = self.layers.add_draft_mut() {
                    add.values_mut().uri = text;
                }
            }
            ConnMsg::LabelText(text) => {
                if let Some(add) = self.layers.add_draft_mut() {
                    add.values_mut().label = text;
                }
            }
            ConnMsg::DeviceNameText(text) => {
                if let Some(add) = self.layers.add_draft_mut() {
                    add.values_mut().device_name = text;
                }
            }
            ConnMsg::Added(Ok(_)) => {}
            ConnMsg::Added(Err(reason)) => {
                c.pairing = None;
                c.feedback(Status::local(Operation::Add, reason));
            }
            ConnMsg::Connect(master) => self.plain_intent(Intent::Connect(master)),
            ConnMsg::Disconnect(master) => self.plain_intent(Intent::Disconnect(master)),
            ConnMsg::AutoConnect(master, on) => return self.set_auto_connect(master, on),
            ConnMsg::AutoConnectSaved(master, Ok(on)) => {
                c.auto_connect.insert(master, Toggle { on, saving: false });
                c.feedback(Status::PreferenceSaved {
                    label: c.label(master),
                    auto: on,
                });
            }
            ConnMsg::AutoConnectSaved(master, Err(reason)) => {
                c.auto_connect.remove(&master);
                c.feedback(Status::local(Operation::SavePreference, reason));
            }
            ConnMsg::RemoveAsk(master) => {
                self.layers.set_remove_master(Some(RemoveAsk {
                    master,
                    revoke: false,
                }));
            }
            ConnMsg::RemoveRevoke(on) => {
                if let Some(ask) = self.layers.remove_master_mut() {
                    ask.revoke = on;
                }
            }
            ConnMsg::RemoveCancel => self.layers.set_remove_master(None),
            ConnMsg::RemoveConfirm => return self.confirm_remove(),
            ConnMsg::Removed(master, result) => self.removed(master, result),
            ConnMsg::DismissStatus => c.status = None,
            ConnMsg::StartFresh => return self.start_fresh(),
            ConnMsg::FreshMoved(result) => return self.fresh_moved(result),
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
                if let Some(row) = detail.devices.iter().flatten().find(|row| row.id == device) {
                    self.layers.set_device_rename(Some(super::DeviceName::new(
                        client_state::view::Q::new(master, device),
                        row.name.clone(),
                        false,
                    )));
                }
            }
            ConnMsg::RevokeAsk(device)
                if device.master() == master
                    && detail
                        .devices
                        .iter()
                        .flatten()
                        .any(|row| row.id == *device.id() && row.revoked_at.is_none()) =>
            {
                self.layers.set_revoke_device(Some(device));
            }
            ConnMsg::RevokeCancel => self.layers.set_revoke_device(None),
            ConnMsg::RevokeConfirm => {
                if let Some(device) = self.layers.take_revoke_device()
                    && device.master() == master
                    && detail
                        .devices
                        .iter()
                        .flatten()
                        .any(|row| row.id == *device.id() && row.revoked_at.is_none())
                {
                    let revoke = Mutation::RevokeDevice {
                        master: device.master(),
                        device: *device.id(),
                    };
                    self.track(
                        Intent::Mutate(revoke),
                        Request::RevokeDevice(device.master()),
                    );
                }
            }
            ConnMsg::RevokeInvite(invite) => {
                self.ask_destructive(crate::app::layers::Destructive::RevokeInvite(invite));
            }
            _ => {}
        }
    }

    pub(crate) fn revoke_invite(
        &mut self,
        invite: client_state::view::Q<client_state::re_exports::InviteId>,
    ) {
        let master = invite.master();
        let revoke = Mutation::RevokeInvite {
            master,
            invite: *invite.id(),
        };
        self.track(Intent::Mutate(revoke), Request::RevokeInvite(master));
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
    pub(crate) fn request_lists(&mut self, master: MasterId) {
        self.track(
            Intent::Read(ReadRequest::ListDevices(master)),
            Request::Devices(master),
        );
        self.track(
            Intent::Read(ReadRequest::ListInvites(master)),
            Request::Invites(master),
        );
    }

    /// Submits an intent nobody waits on; a refusal becomes the status.
    pub(super) fn plain_intent(&mut self, intent: Intent) {
        let Some(sink) = &self.sink else {
            self.connection.feedback(Status::Offline);
            return;
        };
        if let Err(error) = sink.submit(intent) {
            self.connection
                .feedback(Status::local(Operation::Submit, Arc::new(error)));
        }
    }

    /// Submits a connection action and binds replies for the active flow.
    pub(crate) fn track(&mut self, intent: Intent, request: Request) -> bool {
        let Some(sink) = &self.sink else {
            self.connection.feedback(Status::Offline);
            return false;
        };
        match sink.submit(intent) {
            Ok(id) => {
                match request {
                    Request::Pair(master) => self.connection.pair_request = Some((id, master)),
                    Request::RevokeSelf(master) => self.connection.revoke_self = Some((id, master)),
                    Request::Devices(_)
                    | Request::Invites(_)
                    | Request::RevokeDevice(_)
                    | Request::RevokeInvite(_) => {}
                }
                true
            }
            Err(error) => {
                self.connection
                    .feedback(Status::local(Operation::Submit, Arc::new(error)));
                false
            }
        }
    }
}
