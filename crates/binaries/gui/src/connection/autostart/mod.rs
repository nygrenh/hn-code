//! Starting the master of this computer on launch when none is running.
use crate::prelude::*;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use iced::Task;
use process_base::{InviteRequest, LocalMaster};

use super::control::{Busy, LocalAction, LocalState, state_of};
use super::status::{Operation, Status};
use super::{ConnMsg, Connections};
use crate::app::{App, Link, Message};

const START_TIMEOUT: Duration = Duration::from_secs(15);

/// Reads the master's status and starts it only if it is stopped; a running one is left alone.
pub(super) fn ensure_running(master: &LocalMaster, dir: &Path) -> Result<LocalState, Arc<Error>> {
    let failed = |error: process_base::Error| {
        Arc::new(gui_err!(LocalState, "local master operation failed", error))
    };
    let mut state = state_of(master.status(dir).map_err(failed)?);
    if state == LocalState::Stopped {
        master
            .start_background(dir, START_TIMEOUT, InviteRequest::None)
            .map_err(failed)?;
        state = state_of(master.status(dir).map_err(failed)?);
    }
    Ok(state)
}

impl Connections {
    /// Whether launch should start the local master: no masters yet, or one of them runs here.
    pub(super) fn wants_local_master(&self) -> bool {
        self.masters.is_empty() || self.masters.iter().any(|entry| self.is_local(entry))
    }
}

impl App {
    /// Starts the local master after the runtime is up, unless the user only has remote masters.
    pub(crate) fn autostart_local_master(&mut self) -> Task<Message> {
        let c = &mut self.connection;
        let Some(dir) = c.local_data_dir.clone().filter(|_| c.wants_local_master()) else {
            return Task::none();
        };
        if !matches!(self.link, Link::Live(_)) || c.local.busy.is_some() || c.starting_local {
            return Task::none();
        }
        c.local.busy = Some(Busy::Checking);
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || ensure_running(&LocalMaster::locate(), &dir))
                    .await
                    .unwrap_or_else(|error| {
                        Err(Arc::new(gui_err!(
                            LocalState,
                            "local master startup task stopped",
                            error
                        )))
                    })
            },
            |result| Message::Connection(ConnMsg::Autostarted(result)),
        )
    }

    /// Records the outcome and reconnects the local masters that were waiting for it.
    pub(super) fn autostarted(&mut self, result: Result<LocalState, Arc<Error>>) -> Task<Message> {
        let c = &mut self.connection;
        c.local.busy = None;
        match result {
            Ok(state) => {
                let running = matches!(state, LocalState::Running { .. });
                c.local.state = state;
                if !running {
                    return Task::none();
                }
                let waiting: Vec<_> = c
                    .masters
                    .iter()
                    .filter(|entry| c.is_local(entry) && entry.reconnectable())
                    .map(|entry| entry.id)
                    .collect();
                Task::batch(
                    waiting
                        .into_iter()
                        .map(|master| self.connect_after_local_operation(master)),
                )
            }
            Err(reason) => {
                tracing::warn!(%reason, "local master autostart failed");
                c.local.state = LocalState::Unknown;
                c.feedback(Status::start_failure(
                    Operation::Process(LocalAction::Start),
                    reason,
                    c.local_data_dir.as_deref(),
                ));
                Task::none()
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
