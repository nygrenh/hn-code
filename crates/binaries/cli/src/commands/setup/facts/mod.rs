//! What a connected master already holds, as plain rows the wizards read.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::re_exports::{ProfileId, ProjectId, SessionId};
use client_state::view::{ContextWindow, Mode, ReasoningChoice};

/// A model profile.
#[derive(Clone, Debug)]
pub(in crate::commands::setup) struct ProfileRow {
    pub(in crate::commands::setup) id: ProfileId,
    pub(in crate::commands::setup) name: String,
    pub(in crate::commands::setup) model: String,
}

/// A registered project.
#[derive(Clone, Debug)]
pub(in crate::commands::setup) struct ProjectRow {
    pub(in crate::commands::setup) id: ProjectId,
    pub(in crate::commands::setup) name: String,
    pub(in crate::commands::setup) path: String,
}

/// A session.
#[derive(Clone, Debug)]
pub(in crate::commands::setup) struct SessionLite {
    pub(in crate::commands::setup) id: SessionId,
    pub(in crate::commands::setup) project: ProjectId,
    pub(in crate::commands::setup) title: String,
    /// When it was created, as `2026-12-01 09:30 UTC`.
    pub(in crate::commands::setup) created: String,
}

/// The state of one master right after connecting.
#[derive(Clone, Debug)]
pub(in crate::commands::setup) struct Facts {
    pub(in crate::commands::setup) master: MasterId,
    pub(in crate::commands::setup) label: String,
    /// The master runs on this machine.
    pub(in crate::commands::setup) local: bool,
    pub(in crate::commands::setup) device_name: String,
    pub(in crate::commands::setup) profiles: Vec<ProfileRow>,
    pub(in crate::commands::setup) projects: Vec<ProjectRow>,
    pub(in crate::commands::setup) sessions: Vec<SessionLite>,
}

/// A profile to create.
#[derive(Clone, Debug)]
pub(in crate::commands::setup) struct NewProfile {
    pub(in crate::commands::setup) name: String,
    pub(in crate::commands::setup) openrouter: bool,
    pub(in crate::commands::setup) base_url: Option<String>,
    pub(in crate::commands::setup) model: String,
    pub(in crate::commands::setup) context_window: Option<ContextWindow>,
    pub(in crate::commands::setup) reasoning: ReasoningChoice,
    pub(in crate::commands::setup) fallbacks: Vec<String>,
    pub(in crate::commands::setup) deny_data_collection: bool,
    pub(in crate::commands::setup) key: Option<String>,
}

/// A session to create.
#[derive(Clone, Debug)]
pub(in crate::commands::setup) struct NewSession {
    pub(in crate::commands::setup) project: ProjectId,
    pub(in crate::commands::setup) title: Option<String>,
    pub(in crate::commands::setup) mode: Mode,
    pub(in crate::commands::setup) profile: Option<ProfileId>,
}

/// A session's current settings, for the policy wizard.
#[derive(Clone, Debug)]
pub(in crate::commands::setup) struct PolicyFacts {
    pub(in crate::commands::setup) mode: Mode,
    pub(in crate::commands::setup) profile: Option<ProfileId>,
}

/// One policy change; `None` keeps the current value.
#[derive(Clone, Copy, Debug)]
pub(in crate::commands::setup) struct PolicyChange {
    pub(in crate::commands::setup) session: SessionId,
    pub(in crate::commands::setup) mode: Option<Mode>,
    pub(in crate::commands::setup) profile: Option<ProfileId>,
    pub(in crate::commands::setup) timeout: Timeout,
}

/// The approval timeout change.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::commands::setup) enum Timeout {
    Keep,
    Seconds(u32),
    Unlimited,
}
