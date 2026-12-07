//! What the setup flow derives its progress from, and the derivation.
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{Fetch, Remote, RemoteSource};

/// A setup step, in order. `Done` means the user can chat.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Step {
    Master,
    Device,
    Model,
    Project,
    Session,
    Done,
}

impl Step {
    /// Titles of the five steps, for the stepper.
    pub(crate) const TITLES: [&'static str; 5] = [
        "Connect a master",
        "Name this device",
        "Add a model",
        "Add a project",
        "Start a session",
    ];

    /// Position in the stepper; `Done` is past the last step.
    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Master => 0,
            Self::Device => 1,
            Self::Model => 2,
            Self::Project => 3,
            Self::Session => 4,
            Self::Done => 5,
        }
    }
}

/// Why a step cannot be judged yet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Hold {
    /// The master is not connected.
    Offline,
    /// The master's lists are being read.
    Loading,
    /// Reading the master's lists failed.
    Failed,
}

/// What setup needs to know about the master it works with.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct MasterFact {
    pub(crate) id: MasterId,
    pub(crate) label: String,
    pub(crate) ready: bool,
    pub(crate) profiles: Remote<usize>,
    pub(crate) list_fetch: Fetch,
    /// Whether projects and sessions are loaded.
    pub(crate) lists_loaded: bool,
    pub(crate) projects: usize,
    pub(crate) sessions: usize,
}

/// Everything the derivation reads.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Facts {
    /// Masters in the registry.
    pub(crate) masters: usize,
    /// A device name is still to be confirmed after pairing.
    pub(crate) device_pending: bool,
    /// The master setup works with.
    pub(crate) primary: Option<MasterFact>,
}

impl MasterFact {
    /// Why nothing can be judged yet.
    pub(crate) fn hold(&self) -> Option<Hold> {
        if !self.ready {
            return Some(Hold::Offline);
        }
        match (&self.profiles.fetch, &self.list_fetch) {
            (Fetch::Failed(_), _) | (_, Fetch::Failed(_)) => Some(Hold::Failed),
            (Fetch::InFlight, _) | (_, Fetch::InFlight) => Some(Hold::Loading),
            (Fetch::Idle, Fetch::Idle) => (!self.lists_loaded
                || self.profiles.value.is_none()
                || self.profiles.source == RemoteSource::Cache)
                .then_some(Hold::Loading),
        }
    }

    pub(crate) fn profile_count(&self) -> usize {
        self.profiles.value.unwrap_or_default()
    }
}

/// The first incomplete step, and why it cannot be judged if it cannot.
///
/// A master that already has a session counts as set up while its lists are
/// unknown, so a returning user never sees setup flash by.
pub(crate) fn derive(facts: &Facts) -> (Step, Option<Hold>) {
    let Some(master) = facts.primary.as_ref().filter(|_| facts.masters > 0) else {
        return (Step::Master, None);
    };
    if facts.device_pending {
        return (Step::Device, None);
    }
    if let Some(hold) = master.hold() {
        return if master.sessions > 0 {
            (Step::Done, None)
        } else {
            (Step::Model, Some(hold))
        };
    }
    if master.profile_count() == 0 {
        (Step::Model, None)
    } else if master.projects == 0 {
        (Step::Project, None)
    } else if master.sessions == 0 {
        (Step::Session, None)
    } else {
        (Step::Done, None)
    }
}

/// A checklist line's state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Status {
    Done,
    Todo,
    /// Cannot be told yet.
    Unknown,
}

/// The checklist lines, one per setup step before chat.
pub(crate) fn checklist(facts: &Facts) -> [(Step, Status); 5] {
    let master = facts.primary.as_ref().filter(|_| facts.masters > 0);
    let known = |done: bool, hold: bool| match (done, hold) {
        (true, _) => Status::Done,
        (false, true) => Status::Unknown,
        (false, false) => Status::Todo,
    };
    let held = master.is_some_and(|m| m.hold().is_some());
    [
        (Step::Master, known(master.is_some(), false)),
        (
            Step::Device,
            known(master.is_some() && !facts.device_pending, false),
        ),
        (
            Step::Model,
            master.map_or(Status::Todo, |m| known(m.profile_count() > 0, held)),
        ),
        (
            Step::Project,
            master.map_or(Status::Todo, |m| known(m.projects > 0, held)),
        ),
        (
            Step::Session,
            master.map_or(Status::Todo, |m| known(m.sessions > 0, held)),
        ),
    ]
}
