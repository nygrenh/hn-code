//! Guided project and session creation, and session settings, on the shared
//! wizard component. A submission runs as phases and resumes at the failed one.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{MasterId, ProjectId, RuleId};
use client_state::view::{Mode, Q, ToolEffect};

use super::ProfileChoice;

pub(crate) use draft::{EFFECTS, Preset, RuleKind, Wait, Wizard, describe, effect_label};
pub(crate) use folder::CheckError as FolderCheckError;
pub(crate) use pages::{Kind, Page};
pub(crate) use run::Job;
pub(crate) use view::{leave_question, view};

pub(crate) use check::choice_of;

mod check;
mod draft;
mod folder;
mod leave;
mod pages;
mod replies;
mod run;
mod update;
mod view;

/// What the leave question was answered with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Leave {
    /// Stay in the wizard.
    Stay,
    /// Close; what exists stays.
    Keep,
    /// Close and remove what this wizard created.
    Remove,
}

/// Wizard events.
#[derive(Clone, Debug)]
pub(crate) enum WizardMsg {
    Open(Kind),
    /// Closes the wizard, asking first when needed.
    Close,
    Nav(crate::wizard::Nav),
    Master(MasterId),
    /// Picks an existing project.
    Project(Q<ProjectId>),
    /// Switches the session wizard to adding a project.
    AddProject,
    Folder(String),
    Name(String),
    Branch(String),
    Profile(ProfileChoice),
    /// Leaves for the model page, keeping this draft.
    AddModel,
    /// Reads the master's offers again.
    Reload(MasterId),
    Mode(Mode),
    Preset(Preset),
    Wait(Wait),
    WaitSeconds(String),
    Title(String),
    RuleTool(String),
    RuleEffect(ToolEffect),
    RuleKind(RuleKind),
    RuleText(String),
    RuleAdd,
    RuleRemove(usize),
    /// Marks an existing rule for removal, or keeps it again.
    RuleToggle(RuleId),
    /// Reads the session's current rules again.
    ReloadRules,
    /// The answer of a folder check; stale ones are ignored.
    FolderChecked(crate::app::LayerId, u64, Result<(), FolderCheckError>),
    Leave(Leave),
}
