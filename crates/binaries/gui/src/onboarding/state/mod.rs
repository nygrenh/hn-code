//! Setup state: facts from the app, the screen to show, and which keys apply.
use crate::prelude::*;

use client_state::re_exports::MasterId;
use iced::Task;

use crate::app::{App, Link, Message};
use crate::connection::{MasterEntry, connect_blocked, master_place};
use crate::projects::Tracked;
use crate::wizard::Nav;

use super::facts::{Facts, Load, MasterFact, Step, derive};
use super::{DeviceDraft, OnbMsg, Screen};

/// Longest device name, in bytes.
const MAX_NAME: usize = 64;

impl App {
    pub(super) fn setup_master(&self) -> Option<&MasterEntry> {
        let masters = &self.connection.masters;
        masters
            .iter()
            .find(|m| m.ready())
            .or_else(|| masters.first())
    }

    /// What setup progress is derived from.
    pub(crate) fn onboarding_facts(&self) -> Facts {
        let primary = self.setup_master().map(|m| {
            let tracked = &self.catalog.tracked;
            let reading = tracked
                .values()
                .any(|t| matches!(t, Tracked::Profiles(id) | Tracked::Info(id) if *id == m.id));
            let profiles = if self.catalog.offers_failed.contains(&m.id) {
                Load::Failed
            } else if reading || !self.catalog.requested.contains(&m.id) {
                Load::Loading
            } else {
                Load::Ready(
                    self.catalog
                        .offers
                        .get(&m.id)
                        .map_or(0, |offers| offers.profiles.len()),
                )
            };
            let list = &self.model.list;
            MasterFact {
                id: m.id,
                label: m.label.clone(),
                ready: m.ready(),
                profiles,
                lists_loaded: list.loaded,
                projects: list
                    .projects
                    .iter()
                    .filter(|p| p.id.master() == m.id && !p.archived)
                    .count(),
                sessions: list
                    .sessions
                    .iter()
                    .filter(|s| s.id.master() == m.id && !s.archived)
                    .count(),
            }
        });
        Facts {
            masters: self.connection.masters.len(),
            device_pending: self
                .onboarding
                .device
                .as_ref()
                .is_some_and(|d| self.connection.entry(d.master).is_some()),
            primary,
        }
    }

    /// What the window shows for setup.
    pub(crate) fn onboarding_screen(&self) -> Screen {
        let o = &self.onboarding;
        if !o.enabled {
            Screen::Hidden
        } else if o.checklist {
            Screen::Checklist
        } else if o.dismissed {
            Screen::Hidden
        } else {
            match derive(&self.onboarding_facts()) {
                (Step::Done, _) if o.active => Screen::Done,
                (Step::Done, _) => Screen::Hidden,
                (step, hold) => Screen::Step(step, hold),
            }
        }
    }

    /// Whether setup still has a step to do; false while it cannot be told.
    pub(crate) fn onboarding_incomplete(&self) -> bool {
        self.onboarding.enabled && derive(&self.onboarding_facts()).0 != Step::Done
    }

    pub(crate) fn onboarding_visible(&self) -> bool {
        self.onboarding_screen() != Screen::Hidden
    }

    /// Keeps the stepper on the derived step; call after every update.
    pub(crate) fn onboarding_sync(&mut self) {
        if !self.onboarding.enabled {
            return;
        }
        let (step, _) = derive(&self.onboarding_facts());
        if step != Step::Done {
            self.onboarding.active = true;
        }
        self.onboarding.flow.show(step.index());
    }

    /// A master was just paired: confirm this device's name next.
    pub(crate) fn onboarding_paired(&mut self, master: MasterId) {
        if self.onboarding.active {
            self.onboarding.device = Some(DeviceDraft { master, name: None });
            self.onboarding.flow.clean();
        }
    }

    /// Whether Tab, Enter and Escape drive a wizard right now.
    pub(crate) fn wizard_keys_active(&self) -> bool {
        if self.profile_wizard_active() {
            return !self.palette_open() && !self.settings_open();
        }
        if self.palette_open()
            || self.settings_open()
            || self.profiles.is_some()
            || self.catalog.dialog.is_some()
        {
            return false;
        }
        self.catalog.wizard.is_some()
            || self.connection.device.is_some()
            || (!self.connection.open && self.onboarding_screen() != Screen::Hidden)
    }

    /// Routes a wizard key to the open wizard.
    pub(crate) fn wizard_key(&mut self, nav: Nav) -> Task<Message> {
        if self.profile_wizard_active() {
            return self.profiles_nav(nav);
        }
        if self.catalog.wizard.is_some() {
            return self.wizard_msg(crate::projects::wizard::WizardMsg::Nav(nav));
        }
        if self.connection.device.is_some() {
            return self.device_update(crate::connection::DeviceMsg::Nav(nav));
        }
        self.onboarding_update(OnbMsg::Nav(nav))
    }

    /// Why the current step's primary action cannot run.
    pub(crate) fn onboarding_blocked(
        &self,
        step: Step,
        hold: Option<super::Hold>,
    ) -> Option<String> {
        let label = self
            .setup_master()
            .map_or_else(String::new, |m| m.label.clone());
        match (step, hold) {
            (Step::Master, _) => {
                connect_blocked(&self.connection, matches!(self.link, Link::Live(_)))
                    .map(String::from)
            }
            (Step::Device, _) => self.device_blocked(),
            (_, Some(super::Hold::Offline)) => {
                Some(format!("Waiting for {} to connect", master_place(&label)))
            }
            (_, Some(super::Hold::Loading)) => {
                Some(format!("Reading from {}…", master_place(&label)))
            }
            (_, Some(super::Hold::Failed)) => {
                Some(format!("Could not read from {}", master_place(&label)))
            }
            _ => None,
        }
    }

    fn device_blocked(&self) -> Option<String> {
        let draft = self.onboarding.device.as_ref()?;
        let entry = self.connection.entry(draft.master)?;
        let name = self.device_name_shown();
        if name.trim().is_empty() {
            Some("Enter a name for this device".into())
        } else if name.trim().len() > MAX_NAME {
            Some("A name is at most 64 characters".into())
        } else if !entry.ready() {
            Some(format!(
                "Waiting for {} to connect",
                master_place(&entry.label)
            ))
        } else {
            None
        }
    }

    /// The device name field's text.
    pub(crate) fn device_name_shown(&self) -> String {
        let Some(draft) = &self.onboarding.device else {
            return String::new();
        };
        draft.name.clone().unwrap_or_else(|| {
            self.connection
                .entry(draft.master)
                .and_then(|m| m.device.as_ref())
                .map(|d| d.name.clone())
                .unwrap_or_default()
        })
    }
}
