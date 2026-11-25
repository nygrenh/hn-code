//! Pane actions that call the runtime or write `client.db`, off the UI thread.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::view::{Intent, Mutation};
use iced::Task;

use crate::app::{App, Link, Message};

use super::super::{AddForm, ConnMsg, Request, Toggle, invite, store};
use super::msg;

impl App {
    /// Parses the pasted invite, clears the field, and pairs: through the
    /// runtime for a new master, by `Intent::Pair` for a registered one.
    pub(in crate::connection) fn submit_invite(&mut self) -> Task<Message> {
        let c = &mut self.connection;
        if c.pairing.is_some() || c.starting_local {
            return Task::none();
        }
        if c.add.uri.is_blank() {
            c.fail("Paste an invite link first");
            return Task::none();
        }
        let uri = c.add.uri.take();
        let invite = match invite::parse(&uri, &c.add.label, &c.add.device_name) {
            Ok(invite) => invite,
            Err(error) => {
                c.fail(format!("The invite cannot be used: {error}"));
                return Task::none();
            }
        };
        drop(uri);
        let master = invite.master_key.master_id();
        if c.entry(master).is_some() {
            c.pairing = Some(master);
            c.add = AddForm::default();
            let label = c.label(master);
            c.ok(format!("Pairing with {label}…"));
            let pair = Intent::Pair {
                master,
                ticket: invite.ticket,
            };
            if !self.track(pair, Request::Pair(master)) {
                self.connection.pairing = None;
            }
            return Task::none();
        }
        let Link::Live(live) = &self.link else {
            c.fail("The client is not running, so nothing can be paired");
            return Task::none();
        };
        c.pairing = Some(master);
        c.ok(format!("Pairing with {}…", invite.label));
        c.add = AddForm::default();
        let handle = live.handle().clone();
        Task::perform(
            async move {
                handle
                    .add_master(invite)
                    .await
                    .map_err(|error| error.to_string())
            },
            |result| msg(ConnMsg::Added(result)),
        )
    }

    /// Writes connect-on-start to `client.db` off the UI thread.
    pub(super) fn set_auto_connect(&mut self, master: MasterId, on: bool) -> Task<Message> {
        let Link::Live(live) = &self.link else {
            self.connection
                .fail("The client is not running, so nothing can be saved");
            return Task::none();
        };
        let registry = live.registry();
        self.connection
            .auto_connect
            .insert(master, Toggle { on, saving: true });
        Task::perform(
            async move {
                let write = move || store::set_auto_connect(&*registry, master, on);
                match tokio::task::spawn_blocking(write).await {
                    Ok(result) => result
                        .map(|record| record.auto_connect)
                        .map_err(|error| error.to_string()),
                    Err(error) => Err(error.to_string()),
                }
            },
            move |result| msg(ConnMsg::AutoConnectSaved(master, result)),
        )
    }

    pub(super) fn confirm_remove(&mut self) -> Task<Message> {
        let Some(ask) = self.connection.remove.take() else {
            return Task::none();
        };
        if !ask.revoke {
            return self.remove_master(ask.master);
        }
        let entry = self.connection.entry(ask.master);
        let own = entry
            .filter(|entry| entry.ready())
            .and_then(|entry| entry.device.as_ref())
            .map(|device| device.id);
        let Some(device) = own else {
            self.connection
                .fail("Connect the master first to revoke this device; nothing was removed");
            return Task::none();
        };
        let revoke = Mutation::RevokeDevice {
            master: ask.master,
            device,
        };
        if self.track(Intent::Mutate(revoke), Request::RevokeSelf(ask.master)) {
            self.connection.removing = Some(ask.master);
        }
        Task::none()
    }

    /// Forgets `master` locally: credential, registry entry and cache.
    pub(in crate::connection) fn remove_master(&mut self, master: MasterId) -> Task<Message> {
        let Link::Live(live) = &self.link else {
            self.connection
                .fail("The client is not running, so nothing can be removed");
            return Task::none();
        };
        self.connection.removing = Some(master);
        let handle = live.handle().clone();
        Task::perform(
            async move {
                handle
                    .remove_master(master)
                    .await
                    .map_err(|error| error.to_string())
            },
            move |result| msg(ConnMsg::Removed(master, result)),
        )
    }

    pub(super) fn removed(&mut self, master: MasterId, result: Result<(), String>) {
        let c = &mut self.connection;
        c.removing = None;
        let label = c.label(master);
        match result {
            Ok(()) => {
                if c.selected() == Some(master) {
                    c.detail = None;
                }
                c.auto_connect.remove(&master);
                c.ok(format!("Removed {label}"));
                self.refresh_masters();
            }
            Err(reason) => c.fail(format!("{label} was not removed: {reason}")),
        }
    }
}
