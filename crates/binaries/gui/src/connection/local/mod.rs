//! Starting a master on this computer, followed by the normal pairing flow.
use crate::prelude::*;

use std::time::Duration;

use iced::Task;

use crate::app::{App, Link, Message};
use crate::errors::with_reason;

use super::{ConnMsg, ConnectMode, LOCAL_LABEL, SecretText, connect_blocked};

const START_TIMEOUT: Duration = Duration::from_secs(15);

impl App {
    /// The connect form's primary action: start here or pair with a link.
    pub(super) fn connect_go(&mut self) -> Task<Message> {
        let c = &mut self.connection;
        // Not-running is reported by the action itself.
        let Some(add) = self.layers.add_draft_mut() else {
            return Task::none();
        };
        if connect_blocked(c, add, true).is_some() {
            add.attempted = true;
            return Task::none();
        }
        match add.mode {
            ConnectMode::Local => self.start_local_master(),
            ConnectMode::Remote => self.submit_invite(),
        }
    }

    pub(super) fn start_local_master(&mut self) -> Task<Message> {
        let c = &mut self.connection;
        if c.starting_local || c.pairing.is_some() {
            return Task::none();
        }
        if !matches!(self.link, Link::Live(_)) {
            c.fail("hn-code is still starting. Try again in a moment.");
            return Task::none();
        }
        let Some(dir) = c.local_data_dir.clone() else {
            c.fail("hn-code has no place to store a master on this computer.");
            return Task::none();
        };
        c.starting_local = true;
        c.local_form = self.layers.add_draft_id();
        c.ok("Starting the master on this computer…");
        Task::perform(
            async move {
                // The helper owns its startup deadline and reaps a failed child.
                // Keep the blocking join until bounded cleanup finishes.
                tokio::task::spawn_blocking(move || {
                    process_base::start_background_master(&dir, START_TIMEOUT)
                        .map(SecretText::new)
                        .map_err(|error| error.to_string())
                })
                .await
                .unwrap_or_else(|error| Err(error.to_string()))
            },
            |result| Message::Connection(ConnMsg::LocalStarted(result)),
        )
    }

    pub(super) fn local_master_started(
        &mut self,
        result: Result<SecretText, String>,
    ) -> Task<Message> {
        if !self.connection.starting_local {
            return Task::none();
        }
        self.connection.starting_local = false;
        if let Some(id) = self.connection.close_after_start.take() {
            return self
                .shutdown()
                .chain(iced::window::close(id))
                .chain(iced::exit());
        }
        let form = self.connection.local_form.take();
        match result {
            Ok(uri) => {
                if form.is_none() || form != self.layers.add_draft_id() {
                    self.connection.ok("The master started on this computer.");
                    return Task::none();
                }
                let Some(add) = self.layers.add_draft_mut() else {
                    self.connection.ok("The master started on this computer.");
                    return Task::none();
                };
                add.uri = uri;
                if add.label.trim().is_empty() {
                    add.label = LOCAL_LABEL.into();
                }
                self.submit_invite()
            }
            Err(reason) => {
                let mut text = with_reason("The master did not start", &reason);
                if let Some(dir) = &self.connection.local_data_dir {
                    text.push_str(&format!(" Its log is in {}.", dir.join("logs").display()));
                }
                self.connection.fail(text);
                Task::none()
            }
        }
    }
}
