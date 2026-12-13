//! Setup startup policy and selected-master snapshot facts.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;

use crate::app::App;
use crate::connection::MasterEntry;

use super::Step;
use super::facts::{Facts, SetupState, setup_state};

impl App {
    pub(super) fn setup_master(&self) -> Option<&MasterEntry> {
        self.onboarding
            .selected
            .and_then(|id| self.connection.entry(id))
    }

    pub(super) fn onboarding_facts(&self) -> Facts {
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
            self.onboarding.pending_names.contains(&master.id),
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

    pub(crate) fn onboarding_incomplete(&self) -> bool {
        self.onboarding.enabled
            && matches!(
                setup_state(&self.onboarding_facts()),
                Some(SetupState::NoMaster | SetupState::Incomplete)
            )
    }

    pub(crate) fn onboarding_visible(&self) -> bool {
        self.layers.setup_id().is_some()
    }

    pub(crate) fn onboarding_sync(&mut self) {
        let waiting_for_paired_master = self
            .onboarding
            .selected
            .is_some_and(|id| self.onboarding.pending_names.contains(&id));
        if self.setup_master().is_none() && !waiting_for_paired_master {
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
        if !self.onboarding.dismissed && self.onboarding_incomplete() && self.layers.top().is_none()
        {
            self.layers.set_setup(true);
        }
    }

    pub(crate) fn onboarding_paired(&mut self, master: MasterId, origin: crate::app::LayerId) {
        if self
            .layers
            .setup_id()
            .is_some_and(|id| self.layers.parent_of(origin) == Some(id))
        {
            self.onboarding.selected = Some(master);
            if !self.onboarding.pending_names.contains(&master) {
                self.onboarding.pending_names.push(master);
            }
            self.onboarding
                .skipped
                .retain(|(id, _)| *id != Some(master));
        }
    }

    pub(crate) fn onboarding_device_named(&mut self, master: MasterId) {
        self.onboarding.pending_names.retain(|id| *id != master);
        self.onboarding
            .skipped
            .retain(|item| *item != (Some(master), Step::Device));
    }
    pub(crate) fn onboarding_master_removed(&mut self, master: MasterId) {
        if self.onboarding.selected == Some(master) {
            self.onboarding.selected = None;
        }
        self.onboarding.completed.retain(|id| *id != master);
        self.onboarding.pending_names.retain(|id| *id != master);
        self.onboarding
            .skipped
            .retain(|(id, _)| *id != Some(master));
    }
}
