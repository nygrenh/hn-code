//! Setup startup policy and selected-master snapshot facts.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;

use crate::app::App;
use crate::connection::MasterEntry;

use super::Step;
use super::facts::{Facts, SetupState, Status, setup_state, unsettled};

impl App {
    pub(super) fn setup_master(&self) -> Option<&MasterEntry> {
        self.onboarding
            .selected
            .and_then(|id| self.connection.entry(id))
    }

    pub(crate) fn onboarding_facts(&self) -> Facts {
        let Some(master) = self.setup_master() else {
            return Facts {
                selected: self.onboarding.selected.is_some(),
                ..Facts::default()
            };
        };
        let list = self
            .model
            .snapshot
            .master(master.id)
            .map(|view| view.session_list_remote())
            .unwrap_or_default();
        let facts = Facts::from_resources(
            master.ready(),
            master.device.is_some(),
            self.profile_count_remote(master.id),
            list,
        );
        if self.onboarding.completed.contains(&master.id)
            && setup_state(&facts) != Some(SetupState::Incomplete)
        {
            Facts::completed_record(true)
        } else {
            facts
        }
    }

    /// Whether a step is still to do and was not skipped.
    pub(crate) fn onboarding_incomplete(&self) -> bool {
        if !self.onboarding.enabled {
            return false;
        }
        unsettled(&self.onboarding_facts(), |step| {
            self.onboarding_skipped(step)
        })
    }

    pub(super) fn onboarding_skipped(&self, step: Step) -> bool {
        self.onboarding
            .skipped
            .contains(&(self.onboarding.selected, step))
    }

    pub(crate) fn onboarding_visible(&self) -> bool {
        self.layers.setup_id().is_some()
    }

    pub(crate) fn onboarding_sync(&mut self) {
        if self.setup_master().is_none() {
            self.onboarding.selected = self
                .active
                .map(|session| session.master())
                .filter(|id| self.connection.entry(*id).is_some())
                .or_else(|| self.connection.masters.first().map(|entry| entry.id));
        }
        if let Some(master) = self.setup_master().map(|master| master.id) {
            match setup_state(&self.onboarding_facts()) {
                Some(SetupState::Complete) if !self.onboarding.completed.contains(&master) => {
                    self.onboarding.completed.push(master);
                }
                Some(SetupState::Incomplete) => {
                    self.onboarding.completed.retain(|id| *id != master)
                }
                Some(SetupState::Complete | SetupState::NoMaster) | None => {}
            }
        }
        if !self.onboarding.enabled {
            return;
        }
        // Once the user is in a dialog or has a session, Setup no longer opens by itself.
        if self.layers.top().is_none()
            && !self.onboarding.dismissed
            && !self.onboarding.offered
            && self.onboarding_incomplete()
            && self.onboarding_facts().status(Step::Session) != Status::Done
        {
            self.layers.set_setup(true);
        }
        self.onboarding.offered |= self.layers.top().is_some();
    }

    /// A session was started: Setup has served its purpose.
    pub(crate) fn onboarding_session_started(&mut self) {
        if self.layers.setup_id().is_some() {
            self.layers.set_setup(false);
            self.onboarding.dismissed = true;
        }
    }

    pub(crate) fn onboarding_paired(&mut self, master: MasterId, origin: crate::app::LayerId) {
        if self
            .layers
            .setup_id()
            .is_some_and(|id| self.layers.parent_of(origin) == Some(id))
        {
            self.onboarding.selected = Some(master);
            self.onboarding
                .skipped
                .retain(|(id, _)| *id != Some(master));
        }
    }

    pub(crate) fn onboarding_master_removed(&mut self, master: MasterId) {
        if self.onboarding.selected == Some(master) {
            self.onboarding.selected = None;
        }
        self.onboarding.completed.retain(|id| *id != master);
        self.onboarding
            .skipped
            .retain(|(id, _)| *id != Some(master));
    }
}
