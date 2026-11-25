//! Guided project/session creation and queued session policy changes.
use crate::prelude::*;

use client_state::re_exports::{MasterId, ProjectId, SessionId};
use client_state::view::{ApprovalTimeoutChange, IntentId, Mode, Q};

use super::{MasterChoice, ProfileChoice};

pub(crate) use view::view;
mod replies;
mod submit;
mod update;
mod view;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    Project,
    Session,
    Settings(Q<SessionId>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Step {
    Project,
    Options,
    Review,
}

#[derive(Clone, Debug)]
pub(crate) enum WizardMsg {
    Open(Kind),
    Close,
    Master(MasterChoice),
    Project(Q<ProjectId>),
    Name(String),
    Path(String),
    Branch(String),
    Profile(ProfileChoice),
    Mode(Mode),
    Timeout(String),
    Next,
    Back,
    Confirm,
}

#[derive(Debug)]
pub(crate) struct Wizard {
    pub(crate) kind: Kind,
    pub(crate) step: Step,
    pub(crate) master: Option<MasterId>,
    pub(crate) project: Option<Q<ProjectId>>,
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) branch: String,
    pub(crate) profile: Option<ProfileChoice>,
    pub(crate) mode: Mode,
    pub(crate) original_mode: Mode,
    pub(crate) original_profile: Option<super::ProfileChoice>,
    /// Empty keeps current; "unlimited" disables the deadline.
    pub(crate) timeout: String,
    pub(crate) pending: Option<IntentId>,
    pub(crate) uncertain: bool,
    pub(crate) note: Option<String>,
}

impl Wizard {
    pub(crate) fn new(kind: Kind, master: Option<MasterId>) -> Self {
        Self {
            kind,
            master,
            step: if matches!(kind, Kind::Settings(_)) {
                Step::Options
            } else {
                Step::Project
            },
            project: None,
            name: String::new(),
            path: String::new(),
            branch: String::new(),
            profile: None,
            mode: Mode::Ask,
            original_mode: Mode::Ask,
            original_profile: None,
            timeout: String::new(),
            pending: None,
            uncertain: false,
            note: None,
        }
    }

    pub(crate) fn timeout_change(&self) -> Option<ApprovalTimeoutChange> {
        match self.timeout.trim() {
            "" => Some(ApprovalTimeoutChange::Keep),
            "unlimited" => Some(ApprovalTimeoutChange::Unlimited),
            value => value
                .parse::<u32>()
                .ok()
                .filter(|s| (30..=86_400).contains(s))
                .map(ApprovalTimeoutChange::Seconds),
        }
    }
}
