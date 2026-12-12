//! The connect form: start a master here or paste a connection link, with the
//! link validated before anything is sent.
use crate::prelude::*;

use crate::form::{Draft, FieldIssue, Validate};
use client_state::view::InviteParts;

use super::{Connections, SecretText, invite};

pub(in crate::connection) use view::view;

mod view;

/// Where the master to connect runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConnectMode {
    /// Start one on this computer.
    Local,
    /// Pair with one that already runs, using a connection link.
    Remote,
}

const LINK_ID: &str = "connect-link";
const MASTER_LABEL_ID: &str = "connect-master-label";
const DEVICE_NAME_ID: &str = "connect-device-name";

pub(super) struct ConnectValues {
    pub(super) mode: ConnectMode,
    pub(super) uri: SecretText,
    pub(super) label: String,
    pub(super) device_name: String,
}

#[derive(Debug)]
pub(crate) struct AddForm {
    draft: Draft<ConnectValues, (ConnectMode, String, String)>,
    pub(super) reveal: bool,
    pub(super) attempted: bool,
}

impl Default for AddForm {
    fn default() -> Self {
        Self::new(ConnectMode::Local)
    }
}

impl AddForm {
    pub(crate) fn new(mode: ConnectMode) -> Self {
        let device_name = invite::default_device_name();
        let values = ConnectValues {
            mode,
            uri: SecretText::default(),
            label: String::new(),
            device_name: device_name.clone(),
        };
        Self {
            draft: Draft::new(values, (mode, String::new(), device_name)),
            reveal: false,
            attempted: false,
        }
    }

    pub(super) const fn values(&self) -> &ConnectValues {
        self.draft.values()
    }

    pub(super) const fn values_mut(&mut self) -> &mut ConnectValues {
        self.draft.values_mut()
    }

    pub(crate) fn dirty(&self) -> bool {
        !self.values().uri.is_blank()
            || self.draft.is_dirty_by(|input| {
                (
                    input.mode,
                    input.label.trim().to_owned(),
                    input.device_name.trim().to_owned(),
                )
            })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConnectField {
    Link,
    MasterLabel,
    DeviceName,
}

impl ConnectField {
    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Link => LINK_ID,
            Self::MasterLabel => MASTER_LABEL_ID,
            Self::DeviceName => DEVICE_NAME_ID,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConnectIssue {
    MissingLink,
    WrongScheme,
    InvalidLink,
    MissingDeviceName,
    NameTooLong,
}

impl ConnectIssue {
    pub(super) const fn text(self) -> &'static str {
        match self {
            Self::MissingLink => "Paste a connection link to continue",
            Self::WrongScheme => "This is not a connection link. It starts with hn-code://pair?",
            Self::InvalidLink => {
                "This connection link is incomplete or damaged. Ask for a new one."
            }
            Self::MissingDeviceName => "Enter a device name",
            Self::NameTooLong => "Enter a name of at most 64 bytes",
        }
    }
}

fn link_issue(link: &SecretText) -> Option<ConnectIssue> {
    let text = link.expose().trim();
    if text.is_empty() {
        Some(ConnectIssue::MissingLink)
    } else if !text.starts_with("hn-code://pair?") {
        Some(ConnectIssue::WrongScheme)
    } else {
        InviteParts::parse(text)
            .err()
            .map(|_| ConnectIssue::InvalidLink)
    }
}

pub(super) fn link_error(link: &SecretText) -> Option<&'static str> {
    link_issue(link)
        .filter(|issue| *issue != ConnectIssue::MissingLink)
        .map(ConnectIssue::text)
}

impl Validate for AddForm {
    type Field = ConnectField;
    type Issue = ConnectIssue;

    fn validate(&self) -> Vec<FieldIssue<ConnectField, ConnectIssue>> {
        let values = self.values();
        let mut issues = Vec::new();
        if values.mode == ConnectMode::Remote {
            if let Some(issue) = link_issue(&values.uri) {
                issues.push(FieldIssue {
                    field: ConnectField::Link,
                    issue,
                });
            }
            if values.label.trim().len() > client_state::view::MAX_INVITE_LABEL {
                issues.push(FieldIssue {
                    field: ConnectField::MasterLabel,
                    issue: ConnectIssue::NameTooLong,
                });
            }
        }
        let name = values.device_name.trim();
        let issue = if name.is_empty() {
            Some(ConnectIssue::MissingDeviceName)
        } else if name.len() > client_state::view::MAX_INVITE_LABEL {
            Some(ConnectIssue::NameTooLong)
        } else {
            None
        };
        if let Some(issue) = issue {
            issues.push(FieldIssue {
                field: ConnectField::DeviceName,
                issue,
            });
        }
        issues
    }
}

pub(super) fn unavailable(c: &Connections, add: &AddForm, live: bool) -> Option<&'static str> {
    if !live {
        Some("Waiting for hn-code to finish starting")
    } else if c.starting_local {
        Some("Starting the master…")
    } else if c.pairing.is_some() {
        Some("Connecting…")
    } else if add.values().mode == ConnectMode::Local && c.local_data_dir.is_none() {
        Some("No place to store the master is available on this computer")
    } else {
        None
    }
}

#[cfg(test)]
pub(crate) fn connect_blocked(c: &Connections, add: &AddForm, live: bool) -> Option<&'static str> {
    unavailable(c, add, live).or_else(|| add.validate().first().map(|issue| issue.issue.text()))
}

pub(in crate::connection) const fn connect_primary(add: &AddForm) -> &'static str {
    match add.values().mode {
        ConnectMode::Local => "Start master and connect",
        ConnectMode::Remote => "Connect",
    }
}
