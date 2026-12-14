//! One bounded check of the models exposed by a saved profile.
use crate::prelude::*;

use client_state::re_exports::{MasterId, ProfileId};
use client_state::view::{
    ClientEvent, Intent, IntentReply, IntentStatus, LocalModelListStatus, ProfileView,
    ProviderKind, Q, ReadRequest,
};
use iced::Task;

use crate::app::{App, Layer, LayerId, Message};

use super::{LocalModelCheck, ProfileForm};

impl App {
    pub(super) fn check_local_models(
        &mut self,
        owner: LayerId,
        master: MasterId,
        profile_id: ProfileId,
    ) -> Task<Message> {
        if self.layers.focus_key() != Some(owner) || self.layers.profile_owner() != Some(owner) {
            return Task::none();
        }
        if self.layers.profiles().is_some_and(|form| {
            form.local_model_check
                .as_ref()
                .is_some_and(|check| check.asked.is_some())
        }) {
            return Task::none();
        }
        let target = Q::new(master, profile_id);
        let Some(profile) = self.catalog_local_profile(target).cloned() else {
            return Task::none();
        };
        let asked = self.submit_id(Intent::Read(ReadRequest::ListLocalModels(
            master, profile_id,
        )));
        let Some(Layer::Profiles(form)) = self.layers.layer_mut(owner) else {
            return Task::none();
        };
        let profile_revision = profile.revision;
        if form
            .local_saved_profile
            .as_ref()
            .is_some_and(|saved| saved.id == target)
        {
            form.local_saved_profile = Some(profile);
        }
        form.local_model_check = Some(LocalModelCheck {
            profile: target,
            profile_revision,
            asked,
            result: None,
            failed: asked.is_none(),
        });
        Task::none()
    }

    fn catalog_local_profile(&self, id: Q<ProfileId>) -> Option<&ProfileView> {
        self.catalog
            .offers
            .get(&id.master())?
            .profiles
            .iter()
            .find(|profile| profile.id == id && profile.provider.kind() == ProviderKind::OpenAi)
    }

    pub(super) fn current_saved_local_check<'a>(
        &self,
        form: &'a ProfileForm,
    ) -> Option<&'a LocalModelCheck> {
        let saved = form.local_saved_profile.as_ref()?;
        let current = self.catalog_local_profile(saved.id)?;
        let check = form.local_model_check.as_ref()?;
        (check.profile == current.id
            && check.profile_revision == current.revision
            && saved.revision == current.revision
            && saved.model == current.model)
            .then_some(check)
    }

    pub(super) fn saved_local_model_verified(&self, form: &ProfileForm) -> bool {
        self.current_saved_local_check(form)
            .and_then(|check| check.result.as_ref())
            .is_some_and(|result| {
                result.status == LocalModelListStatus::Listed
                    && result
                        .models
                        .iter()
                        .any(|model| model.id == result.configured_model)
            })
    }

    pub(super) fn local_models_event(&mut self, event: &ClientEvent) -> bool {
        let ClientEvent::Intent { id, status, .. } = event else {
            return false;
        };
        let Some(owner) = self.layers.iter().rev().find_map(|layer| {
            let Layer::Profiles(form) = layer else {
                return None;
            };
            form.local_model_check
                .as_ref()
                .is_some_and(|check| check.asked == Some(*id))
                .then(|| self.layers.id_of(layer))?
        }) else {
            return false;
        };
        let Some((profile, requested_revision)) = self.layers.layer(owner).and_then(|layer| {
            let Layer::Profiles(form) = layer else {
                return None;
            };
            let check = form.local_model_check.as_ref()?;
            Some((check.profile, check.profile_revision))
        }) else {
            return false;
        };
        let current_revision = self
            .catalog
            .offers
            .get(&profile.master())
            .and_then(|offers| {
                offers
                    .profiles
                    .iter()
                    .find(|listed| listed.id == profile)
                    .map(|listed| listed.revision)
            });
        let Some(Layer::Profiles(form)) = self.layers.layer_mut(owner) else {
            return false;
        };
        if !matches!(status, IntentStatus::Queued) && current_revision != Some(requested_revision) {
            form.local_model_check = None;
            return true;
        }
        let Some(check) = form.local_model_check.as_mut() else {
            return false;
        };
        match status {
            IntentStatus::Completed(IntentReply::LocalModels(models))
                if models.profile_id == *check.profile.id()
                    && models.profile_revision == requested_revision
                    && current_revision == Some(requested_revision)
                    && self
                        .catalog
                        .offers
                        .get(&check.profile.master())
                        .is_some_and(|offers| {
                            offers.profiles.iter().any(|profile| {
                                profile.id == check.profile
                                    && profile.model == models.configured_model
                            })
                        }) =>
            {
                check.asked = None;
                check.result = Some((**models).clone());
                check.failed = false;
            }
            IntentStatus::Queued => return true,
            IntentStatus::Completed(_) | IntentStatus::Failed(_) | IntentStatus::Conflict(_) => {
                check.asked = None;
                check.result = None;
                check.failed = true;
            }
            IntentStatus::Uncertain => {
                check.asked = None;
                check.result = None;
                check.failed = true;
            }
        }
        true
    }
}
