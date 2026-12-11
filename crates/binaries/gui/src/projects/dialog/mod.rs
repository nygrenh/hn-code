//! The project management dialog state: the register form and its events.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::fmt;

use client_state::re_exports::{MasterId, ProjectId};
use client_state::view::{IntentId, Mutation, Q};

use crate::model::Model;

pub(crate) use view::view;

mod view;

/// Register form state.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Dialog {
    /// The master to register on; `None` picks the only one.
    pub(crate) master: Option<MasterId>,
    /// Project name.
    pub(crate) name: String,
    /// Master-local repository path.
    pub(crate) path: String,
    /// Default branch; empty means detect.
    pub(crate) branch: String,
    pub(crate) registering: Option<IntentId>,
    /// The last outcome shown under the form.
    pub(crate) note: Option<DialogFeedback>,
}

/// Dialog events.
#[derive(Clone, Debug)]
pub(crate) enum DialogMsg {
    Open,
    Close,
    Master(MasterChoice),
    Name(String),
    Path(String),
    Branch(String),
    Register,
    /// Starts renaming a project.
    RenameStart(Q<ProjectId>),
    /// The new name changed.
    RenameInput(String),
    /// Sends the rename.
    RenameSubmit,
    /// Drops the rename.
    RenameCancel,
    /// Archives a project.
    Archive(Q<ProjectId>),
    /// Unarchives a project.
    Unarchive(Q<ProjectId>),
}

/// A master picker entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct MasterChoice(pub(crate) MasterId, pub(crate) String);

impl fmt::Display for MasterChoice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.1)
    }
}

impl Dialog {
    /// The master a registration goes to.
    pub(crate) fn target(&self, model: &Model) -> Option<MasterId> {
        self.master.or(match model.masters.as_slice() {
            [only] => Some(only.id),
            _ => None,
        })
    }

    /// The registration the form describes, when it is complete.
    pub(crate) fn mutation(&self, model: &Model) -> Option<Mutation> {
        let master = self.target(model)?;
        let name = self.name.trim();
        let path = self.path.trim();
        if name.is_empty() || path.is_empty() {
            return None;
        }
        let branch = self.branch.trim();
        Some(Mutation::RegisterProject {
            master,
            name: name.to_owned(),
            repo_path: path.to_owned(),
            default_branch: (!branch.is_empty()).then(|| branch.to_owned()),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DialogFeedback {
    MissingRegistrationFields,
    Registered(String),
    UnexpectedReply,
    RegisterFailed(client_state::view::IntentFailure),
    ActiveSessions(usize),
    Unarchived(String),
    UnarchiveFailed(client_state::view::IntentFailure),
}
