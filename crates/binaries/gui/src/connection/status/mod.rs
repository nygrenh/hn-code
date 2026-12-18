//! Typed feedback from master management and the local desktop operations.
use crate::prelude::*;

use std::path::PathBuf;
use std::sync::Arc;

use client_present::Wording;
use client_state::view::{IntentFailure, MasterPhase, RpcFailure};

use crate::app::Severity;

use super::{LocalAction, Request, master_place, master_subject};

#[derive(Clone, Copy, Debug)]
pub(super) enum Operation {
    Add,
    SavePreference,
    Remove,
    Start,
    Process(LocalAction),
    OpenLog,
    Submit,
}

impl Operation {
    fn title(self) -> &'static str {
        match self {
            Self::Add => "The master was not added",
            Self::SavePreference => "The setting was not saved",
            Self::Remove => "The master was not removed",
            Self::Start => "The master did not start",
            Self::Process(action) => action.failure(),
            Self::OpenLog => "The log folder could not be opened",
            Self::Submit => "The request was not sent",
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum Status {
    Connecting(String),
    Connected {
        label: String,
        device: String,
    },
    PairingRefused {
        label: String,
        failure: RpcFailure,
        local: bool,
    },
    PairingStopped {
        label: String,
        phase: MasterPhase,
    },
    RequestFailed(Request, IntentFailure),
    LocalFailure {
        operation: Operation,
        source: Arc<Error>,
        logs: Option<PathBuf>,
    },
    /// The local master refused data an older version wrote.
    StaleData {
        dir: PathBuf,
    },
    /// Stale data was moved to `aside`.
    MovedAside {
        aside: PathBuf,
    },
    ProcessProgress(LocalAction),
    ProcessDone(LocalAction),
    MasterStarted,
    DeviceRenamed(String),
    DeviceRevoked(String),
    MasterRemoved(String),
    PreferenceSaved {
        label: String,
        auto: bool,
    },
    LinkCreated,
    LinkCopied,
    LinkUsed,
    LinkRevoked,
    MissingDirectory,
    Starting,
    Offline,
    MissingLink,
    InvalidLink {
        explanation: Option<&'static str>,
        source: Arc<Error>,
    },
    RevokeRequiresConnection,
    CredentialStore,
    UnexpectedReply,
}

impl Status {
    pub(super) fn severity(&self) -> Severity {
        match self {
            Self::Connecting(_)
            | Self::Connected { .. }
            | Self::ProcessProgress(_)
            | Self::ProcessDone(_)
            | Self::MasterStarted
            | Self::DeviceRenamed(_)
            | Self::DeviceRevoked(_)
            | Self::MasterRemoved(_)
            | Self::MovedAside { .. }
            | Self::PreferenceSaved { .. }
            | Self::LinkCreated
            | Self::LinkCopied
            | Self::LinkUsed
            | Self::LinkRevoked => Severity::Info,
            Self::MissingLink
            | Self::InvalidLink { .. }
            | Self::RevokeRequiresConnection
            | Self::Starting => Severity::Warning,
            Self::PairingRefused { .. }
            | Self::PairingStopped { .. }
            | Self::RequestFailed(..)
            | Self::LocalFailure { .. }
            | Self::StaleData { .. }
            | Self::MissingDirectory
            | Self::Offline
            | Self::CredentialStore
            | Self::UnexpectedReply => Severity::Error,
        }
    }

    pub(super) fn wording(&self) -> Wording {
        let headline = match self {
            Self::Connecting(label) => format!("Connecting to {}…", master_place(label)),
            Self::Connected { label, device } => {
                format!("Connected to {} as {device}.", master_place(label))
            }
            Self::PairingRefused {
                label,
                failure,
                local,
            } => {
                let why = crate::errors::human_pairing(failure);
                let mut detail = why;
                if *local {
                    detail.push_str(" Choose Start master and connect to try again.");
                }
                return Wording {
                    headline: format!("{} did not accept the connection", master_subject(label))
                        .into(),
                    detail: Some(detail.into()),
                    next: None,
                };
            }
            Self::PairingStopped { label, phase } => {
                let reason = client_present::master_phase(*phase, None);
                return Wording {
                    headline: format!("Connecting to {label} stopped").into(),
                    detail: Some(reason.headline(client_present::Case::Lower).into()),
                    next: reason.next,
                };
            }
            Self::RequestFailed(request, failure) => {
                return super::requests::failure_wording(*request, failure);
            }
            Self::LocalFailure {
                operation,
                source,
                logs,
            } => {
                let reason = std::error::Error::source(source.as_ref())
                    .map_or_else(|| source.to_string(), ToString::to_string);
                let reason = if let Some(path) = logs {
                    format!(
                        "{}. Its log is in {}.",
                        reason.trim_end_matches('.'),
                        path.display()
                    )
                } else {
                    reason
                };
                return Wording::label(operation.title()).with_detail(reason);
            }
            Self::StaleData { dir } => {
                return Wording::label("This data was written by an older version of hn-code")
                    .with_detail(format!(
                        "It is in {}. Start fresh moves that folder aside, without deleting it, and starts again.",
                        dir.display()
                    ));
            }
            Self::MovedAside { aside } => {
                return Wording::label("The old data was moved aside")
                    .with_detail(format!("It is now in {}.", aside.display()));
            }
            Self::ProcessProgress(action) => return Wording::label(action.progress()),
            Self::ProcessDone(action) => return Wording::label(action.done()),
            Self::MasterStarted => return Wording::label("The master started on this computer."),
            Self::DeviceRenamed(name) => format!("Renamed the device to {name}."),
            Self::DeviceRevoked(name) => format!("Revoked {name}."),
            Self::MasterRemoved(label) => format!("Removed {label}"),
            Self::PreferenceSaved { label, auto } => {
                let when = if *auto {
                    "will connect"
                } else {
                    "stays offline"
                };
                format!("{label} {when} when hn-code starts")
            }
            Self::LinkCreated => {
                return Wording::label("Connection link created. It works once, until it expires.");
            }
            Self::LinkCopied => return Wording::label("Connection link copied"),
            Self::LinkUsed => return Wording::label("The new device is connected"),
            Self::LinkRevoked => return Wording::label("Connection link revoked."),
            Self::MissingDirectory => {
                return Wording::label("hn-code has no place to store a master on this computer.");
            }
            Self::Starting => {
                return Wording::label("hn-code is still starting. Try again in a moment.");
            }
            Self::Offline => {
                return Wording::label(
                    "hn-code is not connected to its background service. Restart hn-code.",
                );
            }
            Self::MissingLink => return Wording::label("Paste a connection link first."),
            Self::InvalidLink {
                explanation,
                source,
            } => {
                return Wording::label("This connection link cannot be used")
                    .with_detail(explanation.map_or_else(|| source.to_string(), String::from));
            }
            Self::RevokeRequiresConnection => {
                return Wording::label(
                    "Connect the master first to revoke this device. Nothing was removed.",
                );
            }
            Self::CredentialStore => {
                return Wording::label("The connection could not be saved on this computer")
                    .with_detail("Fix that, then paste a new connection link.");
            }
            Self::UnexpectedReply => {
                return Wording::label(
                    "The master answered in a way this version of hn-code does not understand.",
                );
            }
        };
        Wording {
            headline: headline.into(),
            detail: None,
            next: None,
        }
    }

    /// A failed local start: stale data gets its own status, anything else keeps its reason.
    pub(super) fn start_failure(
        operation: Operation,
        source: Arc<Error>,
        dir: Option<&std::path::Path>,
    ) -> Self {
        match dir {
            Some(dir) if super::fresh::is_stale(source.as_ref()) => {
                tracing::warn!(%source, "local master refused stale data");
                Self::StaleData {
                    dir: dir.to_path_buf(),
                }
            }
            _ => Self::local(operation, source),
        }
    }

    pub(super) fn local(operation: Operation, source: Arc<Error>) -> Self {
        tracing::warn!(?operation, %source, "connection operation failed");
        Self::LocalFailure {
            operation,
            source,
            logs: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    use super::*;

    #[test]
    fn failed_local_operation_keeps_its_source_and_safe_wording() {
        let diagnostic = std::io::Error::other("database is locked");
        let error = Arc::new(gui_err!(LocalStore, "registry write failed", diagnostic));
        let status = Status::local(Operation::SavePreference, Arc::clone(&error));
        let wording = status.wording();
        assert_eq!(wording.headline, "The setting was not saved");
        assert_eq!(wording.detail.as_deref(), Some("database is locked"));
        let Status::LocalFailure { source, .. } = status else {
            panic!("local failure must retain the operation error");
        };
        assert!(Arc::ptr_eq(&source, &error));
        let source = std::error::Error::source(source.as_ref()).unwrap();
        assert!(source.downcast_ref::<std::io::Error>().is_some());
    }

    #[test]
    fn stale_data_names_the_folder_and_is_an_error() {
        let status = Status::StaleData {
            dir: PathBuf::from("/data/hn-code"),
        };
        let wording = status.wording();
        assert_eq!(
            wording.headline,
            "This data was written by an older version of hn-code"
        );
        assert!(wording.detail.unwrap().contains("/data/hn-code"));
        assert_eq!(status.severity(), Severity::Error);
    }

    #[test]
    fn other_start_failures_keep_the_masters_reason() {
        let cause = process_base::Error::new(process_base::ErrorKind::Startup, "port 9 is taken");
        let error = Arc::new(gui_err!(LocalState, "local master startup failed", cause));
        let status = Status::start_failure(
            Operation::Start,
            error,
            Some(std::path::Path::new("/data/hn-code")),
        );
        assert!(matches!(status, Status::LocalFailure { .. }));
        assert_eq!(status.wording().detail.as_deref(), Some("port 9 is taken"));
    }

    #[test]
    fn stale_start_failures_become_the_stale_status() {
        let cause = process_base::Error::new(process_base::ErrorKind::StaleData, "old");
        let error = Arc::new(gui_err!(LocalState, "local master startup failed", cause));
        let status = Status::start_failure(
            Operation::Start,
            error,
            Some(std::path::Path::new("/data/hn-code")),
        );
        assert!(matches!(status, Status::StaleData { .. }));
    }
}
