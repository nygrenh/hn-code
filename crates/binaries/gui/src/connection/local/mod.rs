//! Starting a master on this computer, followed by the normal pairing flow.
use crate::prelude::*;

use std::time::Duration;

use iced::Task;

use crate::app::{App, Link, Message};
use crate::errors::with_reason;

use super::{ConnMsg, ConnectMode, SecretText, connect_blocked};

const START_TIMEOUT: Duration = Duration::from_secs(15);
/// Name given to a master started here.
const LOCAL_LABEL: &str = "This computer";

impl App {
    /// The connect form's primary action: start here or pair with a link.
    pub(super) fn connect_go(&mut self) -> Task<Message> {
        let c = &mut self.connection;
        // Not-running is reported by the action itself.
        if connect_blocked(c, true).is_some() {
            c.add.attempted = true;
            return Task::none();
        }
        match c.add.mode {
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
            c.fail("Tau is still starting. Try again in a moment.");
            return Task::none();
        }
        let Some(dir) = c.local_data_dir.clone() else {
            c.fail("Tau has no place to store a master on this computer.");
            return Task::none();
        };
        c.starting_local = true;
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
        match result {
            Ok(uri) => {
                let add = &mut self.connection.add;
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
