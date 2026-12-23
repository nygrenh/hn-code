//! The project management dialog and its events.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::fmt;

use client_state::re_exports::{MasterId, ProjectId};
use client_state::view::Q;

pub(crate) use view::view;

mod view;

/// Register form state.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Dialog {
    /// The last outcome shown under the form.
    pub(crate) note: Option<DialogFeedback>,
}

/// Dialog events.
#[derive(Clone, Debug)]
pub(crate) enum DialogMsg {
    Open,
    Close,
    AddProject,
    /// Starts renaming a project.
    RenameStart(Q<ProjectId>),
    /// The new name changed.
    RenameInput(String),
    /// Sends the rename.
    RenameSubmit,
    /// Drops the rename.
    RenameCancel,
    /// Shows a project's command environment.
    Environment(Q<ProjectId>),
    /// Archives a project.
    Archive(Q<ProjectId>),
    /// Unarchives a project.
    Unarchive(Q<ProjectId>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DialogFeedback {
    ActiveSessions(usize),
    Unarchived(String),
    UnarchiveFailed(client_state::view::IntentFailure),
}

impl DialogFeedback {
    pub(crate) fn wording(&self) -> client_present::Wording {
        use client_present::Wording;

        match self {
            Self::ActiveSessions(count) => Wording::label("This project has active sessions")
                .with_detail(format!("Archive its {count} active session(s) first.")),
            Self::Unarchived(name) => Wording {
                headline: format!("Unarchived {name}").into(),
                detail: None,
                next: None,
            },
            Self::UnarchiveFailed(error) => super::unarchive::conflict_note(error).map_or_else(
                || client_present::failure(error, None),
                |headline| Wording {
                    headline: headline.into(),
                    detail: None,
                    next: None,
                },
            ),
        }
    }
}

/// A master picker entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct MasterChoice(pub(crate) MasterId, pub(crate) String);

impl fmt::Display for MasterChoice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.1)
    }
}
