//! Where setup sends the user for the steps other flows own.
use crate::prelude::*;

use client_state::re_exports::MasterId;
use iced::Task;

use crate::app::{App, Message};
use crate::profiles::{ProfileForm, SetupStep};
use crate::projects::wizard::{Kind, WizardMsg};

/// A page setup hands over to. Each variant names the master it is for.
///
/// This is the single hook the model, project and session flows plug into:
/// change what [`App::open_route`] does, not the setup screens.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Route {
    /// Add a model profile on this master.
    Model(MasterId),
    /// Register a project on this master.
    Project(MasterId),
    /// Start a session on this master.
    Session(MasterId),
}

impl Route {
    /// The route that completes `step`, for a master.
    pub(crate) const fn of(step: super::Step, master: MasterId) -> Option<Self> {
        match step {
            super::Step::Model => Some(Self::Model(master)),
            super::Step::Project => Some(Self::Project(master)),
            super::Step::Session => Some(Self::Session(master)),
            _ => None,
        }
    }
}

impl App {
    /// Opens the page of `route`.
    pub(crate) fn open_route(&mut self, route: Route) -> Task<Message> {
        match route {
            Route::Model(master) => {
                self.profiles.get_or_insert_with(|| ProfileForm {
                    master: Some(master),
                    step: Some(SetupStep::Provider),
                    ..Default::default()
                });
            }
            Route::Project(master) => self.open_wizard(Kind::Project, master),
            Route::Session(master) => self.open_wizard(Kind::Session, master),
        }
        Task::none()
    }

    fn open_wizard(&mut self, kind: Kind, master: MasterId) {
        self.wizard_update(WizardMsg::Open(kind));
        if let Some(wizard) = &mut self.catalog.wizard {
            wizard.master = Some(master);
        }
    }
}
