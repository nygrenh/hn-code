//! First-run setup: master, this device's name, model, project, session, then
//! chat. Progress is derived from state, so closing hn-code never strands the user;
//! afterwards the same data feeds the Setup checklist.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;

use crate::wizard::{Flow, Nav};

pub(crate) use facts::{Facts, Hold, Load, MasterFact, Status, Step, checklist, derive};
pub(crate) use route::Route;
pub(crate) use view::{view, view_of};

mod facts;
mod route;
mod state;
mod update;
mod view;

/// Setup events.
#[derive(Clone, Debug)]
pub(crate) enum OnbMsg {
    Nav(Nav),
    DeviceName(String),
    /// Opens the Setup checklist.
    OpenChecklist,
    CloseChecklist,
    /// Returns from the checklist to the guided flow.
    Resume,
    /// Leaves the done screen for the newest session.
    OpenChat,
    /// Reads the master's lists again.
    Retry(MasterId),
}

/// The device name being confirmed after pairing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DeviceDraft {
    pub(crate) master: MasterId,
    /// The edited name; `None` keeps the one given at pairing.
    pub(crate) name: Option<String>,
}

/// Setup state of the window.
#[derive(Clone, Debug)]
pub(crate) struct Onboarding {
    /// The client runtime runs, so what setup derives from is real.
    pub(crate) enabled: bool,
    pub(crate) flow: Flow,
    /// Setup was incomplete at some point this run.
    pub(crate) active: bool,
    /// The user left the guided flow; the checklist stays reachable.
    pub(crate) dismissed: bool,
    /// The checklist is showing.
    pub(crate) checklist: bool,
    pub(crate) device: Option<DeviceDraft>,
}

impl Default for Onboarding {
    fn default() -> Self {
        Self {
            enabled: false,
            flow: Flow::new(&Step::TITLES),
            active: false,
            dismissed: false,
            checklist: false,
            device: None,
        }
    }
}

/// What the window shows for setup.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Screen {
    /// The normal window.
    Hidden,
    /// A guided step, held while its data loads when `Some`.
    Step(Step, Option<Hold>),
    /// Setup finished this run.
    Done,
    /// The checklist.
    Checklist,
}
