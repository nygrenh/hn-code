//! Mount ordinary profile lists, creation wizards and edit forms.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{MasterId, ProfileId};
use client_state::view::{ProfileView, ProviderKind};
use iced::Task;

use crate::app::{App, Layer, LayerId, Message};
use crate::form::Draft;

use super::{Editing, ProfileFeedback, ProfileForm, ProfileValues};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum EditMode {
    Fields,
    Key,
}

impl ProfileForm {
    pub(crate) fn adding(master: Option<MasterId>) -> Self {
        let values = ProfileValues {
            master,
            ..ProfileValues::default()
        };
        let mut form = Self {
            wizard: true,
            draft: Draft::new(values.clone(), values),
            ..Self::default()
        };
        form.sync();
        form
    }

    fn editing(profile: &ProfileView) -> Self {
        let values = ProfileValues::from(profile);
        Self {
            editing: Some(Editing {
                original: profile.clone(),
            }),
            draft: Draft::new(values.clone(), values),
            name_typed: true,
            manual: true,
            ..Self::default()
        }
    }

    pub(crate) fn default_kind(&mut self, offered: &[(ProviderKind, String)]) {
        if self.wizard
            && self.kind.is_none()
            && offered
                .iter()
                .any(|(kind, _)| *kind == ProviderKind::OpenRouter)
        {
            let kind = Some(ProviderKind::OpenRouter);
            self.kind = kind;
            self.params.fit(ProviderKind::OpenRouter);
            let mut baseline = self.draft.baseline().clone();
            baseline.kind = kind;
            self.draft.acknowledge(baseline);
        }
    }
}

impl App {
    pub(crate) fn profiles_open(&mut self) {
        if self.layers.profiles().is_none() {
            self.layers.set_profiles(Some(ProfileForm::default()));
        }
    }

    pub(crate) fn profile_wizard_open(&mut self, master: Option<MasterId>) -> Task<Message> {
        let parent = self.layers.focus_key();
        let master = match parent.and_then(|owner| self.layers.layer(owner)) {
            Some(Layer::Profiles(form)) if form.wizard || form.editing_form() => {
                return Task::none();
            }
            Some(Layer::Profiles(form)) => master.or(form.master),
            _ => master,
        };
        let form = ProfileForm::adding(master);
        if let Some(parent) = parent {
            if self
                .layers
                .push_child(parent, Layer::Profiles(Box::new(form)))
                .is_none()
            {
                return Task::none();
            }
        } else {
            self.layers.set_profiles(Some(form));
        }
        self.profile_defaults();
        crate::wizard::focus_first()
    }

    pub(super) fn profile_edit_start(
        &mut self,
        owner: Option<LayerId>,
        master: MasterId,
        profile: ProfileId,
        mode: EditMode,
    ) -> Task<Message> {
        let parent = self.layers.focus_key();
        let active = parent.and_then(|id| self.layers.layer(id));
        if owner.is_some_and(|id| parent != Some(id))
            || matches!(active, Some(Layer::Profiles(form)) if form.wizard || form.editing_form())
            || owner.is_some() && !matches!(active, Some(Layer::Profiles(_)))
        {
            return Task::none();
        }
        let listed = self.catalog.offers.get(&master).and_then(|offers| {
            offers
                .profiles
                .iter()
                .find(|row| row.id == client_state::view::Q::new(master, profile))
        });
        let Some(listed) = listed else {
            if let Some(parent) = parent
                && let Some(Layer::Profiles(form)) = self.layers.layer_mut(parent)
            {
                form.note = Some(ProfileFeedback::Unlisted);
            }
            return Task::none();
        };
        let mut form = ProfileForm::editing(listed);
        let key_only = mode == EditMode::Key;
        form.key_only = key_only;
        form.replace_key = key_only;
        if !key_only && form.is_openrouter() {
            let now = std::time::Instant::now();
            form.search.schedule(now);
            form.fallback_search.schedule(now);
        }
        if let Some(parent) = parent {
            if self
                .layers
                .push_child(parent, Layer::Profiles(Box::new(form)))
                .is_none()
            {
                return Task::none();
            }
        } else {
            self.layers.set_profiles(Some(form));
        }
        crate::wizard::focus_first()
    }

    pub(crate) fn profile_defaults(&mut self) {
        let Some(form) = self.layers.profiles() else {
            return;
        };
        let kinds = form
            .target(&self.model)
            .and_then(|master| self.catalog.offers.get(&master))
            .map(|offers| offers.provider_kinds.clone())
            .unwrap_or_default();
        if let Some(form) = self.layers.profiles_mut() {
            form.default_kind(&kinds);
            form.sync();
        }
    }
}
