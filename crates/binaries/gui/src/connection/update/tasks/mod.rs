//! Pane actions that call the runtime or write `client.db`, off the UI thread.
use crate::prelude::*;

use std::sync::Arc;

use client_runtime::re_exports::MasterId;
use client_state::view::{Intent, Mutation};
use iced::Task;

use crate::app::{App, Link, Message};

use super::super::status::{Operation, Status};

use super::super::connect::link_error;
use super::super::{ConnMsg, Request, Toggle, invite, store};
use super::msg;

impl App {
    /// Parses the pasted connection link and pairs: through the runtime for a
    /// new master, by `Intent::Pair` for a registered one. A link that cannot
    /// be used stays in the field for correction; a sent one is cleared.
    pub(in crate::connection) fn submit_invite(&mut self) -> Task<Message> {
        let c = &mut self.connection;
        if c.pairing.is_some() || c.starting_local {
            return Task::none();
        }
        let form_id = self.layers.add_draft_id();
        let Some(add) = self.layers.add_draft_mut() else {
            return Task::none();
        };
        c.pairing_mode = Some(add.values().mode);
        let values = add.values();
        if values.uri.is_blank() {
            add.attempted = true;
            c.feedback(Status::MissingLink);
            return Task::none();
        }
        let invite = match invite::parse(&values.uri, &values.label, &values.device_name) {
            Ok(invite) => invite,
            Err(error) => {
                let explanation = link_error(&values.uri);
                add.attempted = true;
                c.feedback(Status::InvalidLink {
                    explanation,
                    source: Arc::new(error),
                });
                return Task::none();
            }
        };
        drop(add.values_mut().uri.take());
        let master = invite.master_key.master_id();
        c.pair_form = form_id;
        if c.entry(master).is_some() {
            c.pairing = Some(master);
            let label = c.label(master);
            c.feedback(Status::Connecting(label));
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
            c.feedback(Status::Offline);
            return Task::none();
        };
        c.pairing = Some(master);
        c.feedback(Status::Connecting(invite.label.clone()));
        let handle = live.handle().clone();
        Task::perform(
            async move {
                handle.add_master(invite).await.map_err(|error| {
                    Arc::new(gui_err!(
                        LocalStore,
                        "master registry operation failed",
                        error
                    ))
                })
            },
            |result| msg(ConnMsg::Added(result)),
        )
    }

    /// Writes connect-on-start to `client.db` off the UI thread.
    pub(super) fn set_auto_connect(&mut self, master: MasterId, on: bool) -> Task<Message> {
        let Link::Live(live) = &self.link else {
            self.connection.feedback(Status::Offline);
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
                    Ok(result) => result.map(|record| record.auto_connect).map_err(|error| {
                        Arc::new(gui_err!(
                            LocalStore,
                            "master registry operation failed",
                            error
                        ))
                    }),
                    Err(error) => Err(Arc::new(gui_err!(
                        LocalStore,
                        "master registry task stopped",
                        error
                    ))),
                }
            },
            move |result| msg(ConnMsg::AutoConnectSaved(master, result)),
        )
    }

    pub(super) fn confirm_remove(&mut self) -> Task<Message> {
        let Some(ask) = self.layers.take_remove_master() else {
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
            self.connection.feedback(Status::RevokeRequiresConnection);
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
            self.connection.feedback(Status::Offline);
            return Task::none();
        };
        self.connection.removing = Some(master);
        let handle = live.handle().clone();
        Task::perform(
            async move {
                handle.remove_master(master).await.map_err(|error| {
                    Arc::new(gui_err!(
                        LocalStore,
                        "master registry operation failed",
                        error
                    ))
                })
            },
            move |result| msg(ConnMsg::Removed(master, result)),
        )
    }

    pub(super) fn removed(&mut self, master: MasterId, result: Result<(), Arc<Error>>) {
        let c = &mut self.connection;
        c.removing = None;
        let label = c.label(master);
        match result {
            Ok(()) => {
                if c.selected() == Some(master) {
                    c.detail = None;
                }
                c.auto_connect.remove(&master);
                c.feedback(Status::MasterRemoved(label));
                self.onboarding_master_removed(master);
                self.refresh_masters();
            }
            Err(reason) => c.feedback(Status::local(Operation::Remove, reason)),
        }
    }
}
