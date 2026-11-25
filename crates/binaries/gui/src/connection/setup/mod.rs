//! First-launch local server startup, followed by the normal pairing flow.
use crate::prelude::*;

use std::time::Duration;

use iced::Task;

use crate::app::{App, Link, Message};

use super::{ConnMsg, SecretText};

const START_TIMEOUT: Duration = Duration::from_secs(15);

impl App {
    pub(super) fn start_local_master(&mut self) -> Task<Message> {
        let c = &mut self.connection;
        if c.starting_local || c.pairing.is_some() {
            return Task::none();
        }
        if !matches!(self.link, Link::Live(_)) {
            c.fail("The client must be running before starting a local master");
            return Task::none();
        }
        let Some(dir) = c.local_data_dir.clone() else {
            c.fail("No local data directory is available; set TAU_DATA_DIR");
            return Task::none();
        };
        c.starting_local = true;
        c.ok("Starting the local master…");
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
                self.connection.add.uri = uri;
                self.submit_invite()
            }
            Err(reason) => {
                self.connection
                    .fail(format!("Local master did not start: {reason}"));
                Task::none()
            }
        }
    }
}
