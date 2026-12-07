//! Start, stop and restart of the master on this computer, with its status.
use crate::prelude::*;

use std::path::Path;
use std::time::Duration;

use client_runtime::re_exports::MasterId;
use client_state::view::Intent;
use iced::Task;
use process_base::{InviteRequest, LocalMaster, LocalMasterStatus};

use crate::app::{App, Message};
use crate::errors::with_reason;

use super::{ConnMsg, Connections, MasterEntry};

/// Readiness bound of a start.
const START_TIMEOUT: Duration = Duration::from_secs(15);

/// What the user asked the local master to do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LocalAction {
    Start,
    Stop,
    Restart,
}

impl LocalAction {
    /// The progress line while the action runs.
    pub(super) const fn progress(self) -> &'static str {
        match self {
            Self::Start => "Starting the master…",
            Self::Stop => "Stopping the master…",
            Self::Restart => "Restarting the master…",
        }
    }

    const fn failure(self) -> &'static str {
        match self {
            Self::Start => "The master did not start",
            Self::Stop => "The master did not stop",
            Self::Restart => "The master did not restart",
        }
    }

    const fn done(self) -> &'static str {
        match self {
            Self::Start => "The master is running.",
            Self::Stop => "The master is stopped.",
            Self::Restart => "The master restarted.",
        }
    }
}

/// What is known of the master on this computer.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) enum LocalState {
    #[default]
    Unknown,
    Stopped,
    Running {
        address: String,
        version: String,
    },
}

/// How a master entry relates to the master of this computer's data dir.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Locality {
    /// Not a loopback master, or no data dir is known.
    Remote,
    /// Loopback, but the running master listens on another port.
    Other,
    /// Loopback and not running, so it cannot be confirmed.
    Maybe,
    /// The running master listens on this entry's port.
    This,
}

/// The port of an endpoint such as `ws://127.0.0.1:7000`.
fn endpoint_port(endpoint: &str) -> Option<u16> {
    let host = endpoint.split("://").last()?.split('/').next()?;
    host.rsplit(':').next()?.parse().ok()
}

/// What the control is waiting for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Busy {
    Checking,
    Doing(LocalAction),
}

/// Status and the running action of the local master.
#[derive(Clone, Debug, Default)]
pub(crate) struct LocalControl {
    pub(crate) state: LocalState,
    pub(crate) busy: Option<Busy>,
    /// The master entry the work was started from; reconnected after a start.
    target: Option<MasterId>,
}

impl LocalControl {
    /// Whether `entry` is the master of this computer, judged by the bound port once known.
    pub(crate) fn locality(&self, c: &Connections, entry: &MasterEntry) -> Locality {
        if !c.is_local(entry) {
            return Locality::Remote;
        }
        match &self.state {
            LocalState::Running { address, .. } => {
                let bound = endpoint_port(address);
                if bound.is_some() && entry.endpoints.iter().any(|e| endpoint_port(e) == bound) {
                    Locality::This
                } else {
                    Locality::Other
                }
            }
            _ => Locality::Maybe,
        }
    }

    /// Whether to offer "Start it": the local master is not running and hn-code cannot reach it.
    pub(crate) fn offers_start(&self, c: &Connections, entry: &MasterEntry) -> bool {
        self.busy.is_none()
            && !c.starting_local
            && !matches!(self.state, LocalState::Running { .. })
            && self.locality(c, entry) == Locality::Maybe
            && entry.can_connect()
    }
}

fn state_of(status: LocalMasterStatus) -> LocalState {
    match status {
        LocalMasterStatus::Stopped => LocalState::Stopped,
        LocalMasterStatus::Running(master) => LocalState::Running {
            address: master.listen().to_string(),
            version: master.version().to_owned(),
        },
    }
}

/// Whether every endpoint of `entry` is on this computer.
pub(crate) fn is_loopback(entry: &MasterEntry) -> bool {
    !entry.endpoints.is_empty()
        && entry.endpoints.iter().all(|endpoint| {
            let host = endpoint.split("://").last().unwrap_or_default();
            ["127.0.0.1", "localhost", "[::1]"]
                .iter()
                .any(|local| host.starts_with(local))
        })
}

/// Blocking work. Every process-base call carries its own bound.
fn run(dir: &Path, action: Option<LocalAction>) -> Result<LocalState, String> {
    let master = LocalMaster::locate();
    let text = |error: process_base::Error| error.to_string();
    if matches!(action, Some(LocalAction::Stop | LocalAction::Restart)) {
        master.stop(dir).map_err(text)?;
    }
    if matches!(action, Some(LocalAction::Start | LocalAction::Restart)) {
        master
            .start_background(dir, START_TIMEOUT, InviteRequest::None)
            .map_err(text)?;
    }
    master.status(dir).map(state_of).map_err(text)
}

impl Connections {
    /// Whether `entry` is a master this computer runs.
    pub(crate) fn is_local(&self, entry: &MasterEntry) -> bool {
        self.local_data_dir.is_some() && is_loopback(entry)
    }
}

impl App {
    /// Reads the status when `master` is a local one.
    pub(super) fn local_refresh_for(&mut self, master: MasterId) -> Task<Message> {
        let local = self
            .connection
            .entry(master)
            .is_some_and(|entry| self.connection.is_local(entry));
        if !local || self.connection.local.busy.is_some() {
            return Task::none();
        }
        self.local_task(None, Busy::Checking, master)
    }

    pub(super) fn local_do(&mut self, master: MasterId, action: LocalAction) -> Task<Message> {
        let c = &mut self.connection;
        if c.local.busy.is_some() || c.starting_local || c.pairing.is_some() {
            return Task::none();
        }
        if c.local_data_dir.is_none() {
            c.fail("hn-code has no place to keep a master on this computer.");
            return Task::none();
        }
        c.ok(action.progress());
        self.local_task(Some(action), Busy::Doing(action), master)
    }

    fn local_task(
        &mut self,
        action: Option<LocalAction>,
        busy: Busy,
        master: MasterId,
    ) -> Task<Message> {
        let Some(dir) = self.connection.local_data_dir.clone() else {
            return Task::none();
        };
        self.connection.local.busy = Some(busy);
        self.connection.local.target = Some(master);
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || run(&dir, action))
                    .await
                    .unwrap_or_else(|error| Err(error.to_string()))
            },
            move |result| Message::Connection(ConnMsg::LocalDone(action, result)),
        )
    }

    /// Applies the result of a status check (`action` none) or an action.
    pub(super) fn local_done(
        &mut self,
        action: Option<LocalAction>,
        result: Result<LocalState, String>,
    ) -> Task<Message> {
        let c = &mut self.connection;
        if c.local.busy.take().is_none() {
            return Task::none();
        }
        let target = c.local.target.take();
        match (action, result) {
            (Some(action), Ok(state)) => {
                let running = matches!(state, LocalState::Running { .. });
                c.local.state = state;
                c.ok(action.done());
                let reconnect = target
                    .filter(|_| running && action != LocalAction::Stop)
                    .filter(|id| c.entry(*id).is_some_and(MasterEntry::can_connect));
                if let Some(master) = reconnect {
                    self.plain_intent(Intent::Connect(master));
                }
            }
            (Some(action), Err(reason)) => {
                c.fail(with_reason(action.failure(), &reason));
                c.local.state = LocalState::Unknown;
                // The real state after a failure is unknown; read it again.
                return target.map_or_else(Task::none, |master| self.local_refresh_for(master));
            }
            (None, Ok(state)) => c.local.state = state,
            (None, Err(_)) => c.local.state = LocalState::Unknown,
        }
        Task::none()
    }

    /// Opens the log folder of the local master in the file manager.
    pub(super) fn open_log_folder(&self) -> Task<Message> {
        let Some(dir) = self.connection.local_data_dir.as_ref() else {
            return Task::none();
        };
        let logs = dir.join("logs");
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || open_folder(&logs))
                    .await
                    .unwrap_or_else(|error| Err(error.to_string()))
            },
            |result| Message::Connection(ConnMsg::LogOpened(result)),
        )
    }

    pub(super) fn log_opened(&mut self, result: Result<(), String>) {
        if let Err(reason) = result {
            self.connection
                .fail(with_reason("The log folder could not be opened", &reason));
        }
    }
}

fn open_folder(path: &Path) -> Result<(), String> {
    let opener = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = std::process::Command::new(opener)
        .arg(path)
        .spawn()
        .map_err(|error| error.to_string())?;
    // Reaped off the pool; some openers outlive the call.
    drop(std::thread::spawn(move || child.wait()));
    Ok(())
}
