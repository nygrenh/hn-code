//! The session settings form: model, mode, permissions and approval wait.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{RuleId, SessionId};
use client_state::view::{Mode, Q, ToolEffect};

use super::ProfileChoice;

pub(crate) use draft::{
    EFFECTS, Preset, RuleKind, Wait, Wizard, describe, describe_existing, effect_label,
};
pub(crate) use run::Job;
pub(crate) use view::view;

pub(crate) use check::choice_of;

mod check;
mod draft;
mod replies;
mod run;
mod update;
mod view;

/// Settings form events.
#[derive(Clone, Debug)]
pub(crate) enum WizardMsg {
    /// Opens the settings of a session.
    Open(Q<SessionId>),
    /// Closes the form, asking first when it has unsaved edits.
    Close,
    Nav(crate::wizard::Nav),
    Profile(ProfileChoice),
    /// Leaves for the model page, keeping this draft.
    AddModel,
    /// Reads the master's offers again.
    Reload(client_state::re_exports::MasterId),
    Mode(Mode),
    Preset(Preset),
    Wait(Wait),
    WaitSeconds(String),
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
}
