//! Starting the wizard: for a new profile, or prefilled from a listed one.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{MasterId, ProfileId};
use client_state::view::{ProfileView, ProviderKind};
use iced::Task;

use crate::app::{App, Message};

use super::{Editing, ParamsDraft, ProfileForm, RoutingDraft};

impl ProfileForm {
    /// A wizard for a new profile.
    fn adding(master: Option<MasterId>, from_list: bool) -> Self {
        let mut form = Self {
            wizard: true,
            from_list,
            fresh: true,
            master,
            ..Self::default()
        };
        form.sync();
        form.flow.clean();
        form
    }

    /// A wizard editing `profile`, prefilled.
    fn editing(profile: &ProfileView, from_list: bool) -> Self {
        let routing = profile
            .provider
            .openrouter()
            .map(RoutingDraft::from)
            .unwrap_or_default();
        let mut form = Self {
            wizard: true,
            from_list,
            master: Some(profile.id.master()),
            editing: Some(Editing {
                original: profile.clone(),
            }),
            name: profile.name.clone(),
            name_typed: true,
            kind: Some(profile.provider.kind()),
            model: profile.model.clone(),
            base_url: profile.base_url.clone().unwrap_or_default(),
            params: ParamsDraft::from(&profile.params),
            routing,
            ..Self::default()
        };
        form.sync();
        form.flow.clean();
        form
    }

    /// Picks OpenRouter, the recommended provider, once the master offers it.
    pub(crate) fn default_kind(&mut self, offered: &[(ProviderKind, String)]) {
        if self.editing.is_none()
            && self.kind.is_none()
            && offered.iter().any(|(k, _)| *k == ProviderKind::OpenRouter)
        {
            self.kind = Some(ProviderKind::OpenRouter);
            self.params.fit(ProviderKind::OpenRouter);
        }
    }
}

impl App {
    /// Shows the list of profiles, keeping a draft that is open.
    pub(crate) fn profiles_open(&mut self) {
        self.profiles.get_or_insert_with(ProfileForm::default);
    }

    /// Opens the wizard for a new profile, keeping a draft that is open.
    pub(crate) fn profile_wizard_open(&mut self, master: Option<MasterId>) -> Task<Message> {
        match &mut self.profiles {
            Some(form) if form.wizard => return Task::none(),
            Some(form) => {
                let master = master.or(form.master);
                *form = ProfileForm::adding(master, true);
            }
            None => self.profiles = Some(ProfileForm::adding(master, false)),
        }
        self.profile_defaults();
        crate::wizard::focus_first()
    }

    /// Loads a listed profile into the wizard.
    pub(super) fn profile_edit_start(
        &mut self,
        master: MasterId,
        profile: ProfileId,
    ) -> Task<Message> {
        let listed = self
            .catalog
            .offers
            .get(&master)
            .and_then(|o| o.profiles.iter().find(|p| *p.id.id() == profile))
            .cloned();
        let Some(form) = &mut self.profiles else {
            return Task::none();
        };
        let Some(listed) = listed else {
            form.note = Some("That profile is no longer listed; refresh the list".into());
            return Task::none();
        };
        let rekey = form.rekey.take();
        *form = ProfileForm {
            rekey,
            ..ProfileForm::editing(&listed, true)
        };
        crate::wizard::focus_first()
    }

    /// Applies the recommended provider and the steps it brings.
    pub(crate) fn profile_defaults(&mut self) {
        let Some(form) = &self.profiles else { return };
        let kinds = form
            .target(&self.model)
            .and_then(|master| self.catalog.offers.get(&master))
            .map(|o| o.provider_kinds.clone())
            .unwrap_or_default();
        if let Some(form) = &mut self.profiles {
            form.default_kind(&kinds);
            form.sync();
        }
    }

    /// Leaves the wizard: back to the list it came from, or closes the screen.
    pub(crate) fn profile_leave(&mut self) {
        match &mut self.profiles {
            Some(form) if form.from_list => {
                *form = ProfileForm {
                    rekey: form.rekey.take(),
                    ..ProfileForm::default()
                };
            }
            _ => self.profiles = None,
        }
    }
}
