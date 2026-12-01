//! What each page needs before it can advance, and the data it reads.
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{MasterPhase, ProfileView};

use crate::app::App;
use crate::connection::master_place;
use crate::onboarding::Load;
use crate::projects::{ProfileChoice, Tracked};

use super::{Kind, Page, Wizard, folder};

const MAX_TEXT: usize = 120;

/// A profile as the pickers list it.
pub(crate) fn choice_of(profile: &ProfileView) -> ProfileChoice {
    ProfileChoice::Profile(
        *profile.id.id(),
        format!("{} · {}", profile.name, profile.model),
    )
}

impl App {
    /// Where the master is, to follow "on", "from" or "for".
    pub(crate) fn wizard_master_label(&self, master: Option<MasterId>) -> String {
        self.model
            .masters
            .iter()
            .find(|m| Some(m.id) == master)
            .map_or_else(|| "the master".into(), |m| master_place(&m.label))
    }

    fn wizard_master_ready(&self, master: Option<MasterId>) -> bool {
        self.model
            .masters
            .iter()
            .any(|m| Some(m.id) == master && matches!(m.phase, MasterPhase::Ready))
    }

    /// Whether the master runs on this computer, so its folders can be looked at.
    pub(crate) fn wizard_master_local(&self, master: Option<MasterId>) -> bool {
        self.connection
            .masters
            .iter()
            .find(|m| Some(m.id) == master)
            .is_some_and(|m| folder::is_local(&m.endpoints))
    }

    /// What is known of the master's models and modes.
    pub(crate) fn wizard_load(&self, master: MasterId) -> Load {
        let offers = self.catalog.offers.get(&master);
        if let Some(offers) = offers.filter(|o| !o.profiles.is_empty() && !o.modes.is_empty()) {
            return Load::Ready(offers.profiles.len());
        }
        let reading = self
            .catalog
            .tracked
            .values()
            .any(|t| matches!(t, Tracked::Profiles(id) | Tracked::Info(id) if *id == master));
        if self.catalog.offers_failed.contains(&master) {
            Load::Failed
        } else if reading || !self.catalog.requested.contains(&master) {
            Load::Loading
        } else {
            Load::Ready(offers.map_or(0, |o| o.profiles.len()))
        }
    }

    /// Whether the session wizard is adding a project: asked for, or nothing to pick.
    pub(crate) fn wizard_adding(&self, w: &Wizard) -> bool {
        match w.kind {
            Kind::Project => true,
            Kind::Session => {
                w.adding
                    || w.registered.is_some()
                    || (self.model.list.loaded
                        && self.model.list.projects.iter().all(|p| p.archived))
            }
            Kind::Settings(_) => false,
        }
    }

    /// The model the wizard will use: the pick, the one just added, or the only one.
    pub(crate) fn wizard_profile(&self, w: &Wizard) -> Option<ProfileChoice> {
        if let Some(pick) = &w.profile {
            return Some(pick.clone());
        }
        if matches!(w.kind, Kind::Settings(_)) {
            return None;
        }
        let offers = self.catalog.offers.get(&w.master?)?;
        let added = w.newly_added(offers.profiles.iter().map(|p| p.id.id()));
        let sole =
            (offers.profiles.len() == 1).then(|| offers.profiles.first().map(|p| *p.id.id()));
        let id = added.or(sole.flatten())?;
        offers
            .profiles
            .iter()
            .find(|p| *p.id.id() == id)
            .map(choice_of)
    }

    /// Why the folder cannot be used, by its shape or after a refusal.
    pub(crate) fn wizard_folder_issue(&self, w: &Wizard) -> Option<String> {
        folder::shape(&w.folder)
            .err()
            .or_else(|| w.folder_error.clone())
    }

    fn wizard_master_issue(&self, w: &Wizard) -> Option<String> {
        let Some(master) = w.master else {
            return Some("Connect a master first".into());
        };
        (!self.wizard_master_ready(Some(master))).then(|| {
            format!(
                "Waiting for {} to connect",
                self.wizard_master_label(Some(master))
            )
        })
    }

    fn wizard_project_issue(&self, w: &Wizard) -> Option<String> {
        if self.wizard_adding(w) && w.registered.is_none() {
            return self
                .wizard_folder_issue(w)
                .or_else(|| self.wizard_name_issue(w))
                .or_else(|| self.wizard_master_issue(w));
        }
        let usable = w.project.is_some_and(|id| {
            self.model
                .list
                .projects
                .iter()
                .any(|p| p.id == id && !p.archived)
        });
        if !self.model.list.loaded {
            return Some("Reading your projects…".into());
        }
        if !usable {
            return Some("Choose a project".into());
        }
        self.wizard_master_issue(w)
    }

    pub(crate) fn wizard_name_issue(&self, w: &Wizard) -> Option<String> {
        let name = w.name_shown();
        if name.trim().is_empty() {
            Some("Give the project a name".into())
        } else if name.trim().chars().count() > MAX_TEXT {
            Some(format!("A name is at most {MAX_TEXT} characters"))
        } else {
            None
        }
    }

    fn wizard_model_issue(&self, w: &Wizard) -> Option<String> {
        if let Some(issue) = self.wizard_master_issue(w) {
            return Some(issue);
        }
        let master = w.master?;
        let label = self.wizard_master_label(Some(master));
        match self.wizard_load(master) {
            Load::Loading => Some(format!("Reading your models from {label}…")),
            Load::Failed => Some(format!("Could not read the models from {label}")),
            Load::Ready(0) => Some("Add a model to continue".into()),
            Load::Ready(_) => {
                let profile = self.wizard_profile(w);
                let offered = self.catalog.offers.get(&master);
                match profile.as_ref().and_then(ProfileChoice::profile) {
                    None if matches!(w.kind, Kind::Settings(_)) => None,
                    None => Some("Choose a model".into()),
                    Some(id)
                        if offered.is_some_and(|o| o.profiles.iter().any(|p| *p.id.id() == id)) =>
                    {
                        None
                    }
                    Some(_) => Some("That model is gone. Choose another".into()),
                }
            }
        }
    }

    fn wizard_mode_issue(&self, w: &Wizard) -> Option<String> {
        let master = w.master?;
        let label = self.wizard_master_label(Some(master));
        let modes = self.catalog.offers.get(&master).map(|o| &o.modes);
        match modes {
            None => Some(format!("Reading what is offered on {label}…")),
            Some(modes) if modes.is_empty() => Some(format!("Reading what is offered on {label}…")),
            Some(modes) if !modes.contains(&w.mode) => {
                Some(format!("That way of working is not offered on {label}"))
            }
            Some(_) => None,
        }
    }

    fn wizard_page_issue(&self, w: &Wizard, page: Page) -> Option<String> {
        match page {
            Page::Folder => self
                .wizard_folder_issue(w)
                .or_else(|| self.wizard_master_issue(w)),
            Page::Name => self.wizard_name_issue(w),
            Page::Project => self.wizard_project_issue(w),
            Page::Model => self.wizard_model_issue(w),
            Page::Mode => self.wizard_mode_issue(w),
            Page::Permissions => None,
            Page::Wait => w
                .wait_change()
                .is_none()
                .then(|| "Enter a wait between 30 and 86400 seconds".into()),
            Page::Title => (w.title.trim().chars().count() > MAX_TEXT)
                .then(|| format!("A title is at most {MAX_TEXT} characters")),
            Page::Review => self.wizard_review_issue(w),
        }
    }

    fn wizard_review_issue(&self, w: &Wizard) -> Option<String> {
        let earlier = w.kind.pages().iter().filter(|p| **p != Page::Review);
        if let Some(issue) = earlier.filter_map(|p| self.wizard_page_issue(w, *p)).next() {
            return Some(issue);
        }
        if let Kind::Settings(session) = w.kind {
            if !self.model.row(session).is_some_and(|row| !row.archived) {
                return Some("The session is no longer available".into());
            }
            if !self.wizard_settings_changed(w) {
                return Some("Nothing changed yet".into());
            }
        }
        None
    }

    /// Why the primary button of the current page is disabled.
    pub(crate) fn wizard_blocked(&self, w: &Wizard) -> Option<String> {
        if w.checking.is_some() {
            return Some("Checking the folder…".into());
        }
        self.wizard_page_issue(w, w.page())
    }

    /// Whether the settings wizard would change the session.
    pub(crate) fn wizard_settings_changed(&self, w: &Wizard) -> bool {
        let profile = self
            .wizard_profile(w)
            .as_ref()
            .and_then(ProfileChoice::profile);
        let before = w.original_profile.as_ref().and_then(ProfileChoice::profile);
        w.mode != w.original_mode
            || profile.is_some_and(|id| Some(id) != before)
            || w.policy_changes()
    }
}
