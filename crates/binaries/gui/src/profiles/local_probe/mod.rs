//! One-shot model discovery for a local endpoint before a profile is saved.
use crate::prelude::*;

use client_state::view::{Intent, IntentReply, IntentStatus, ProviderKind, SecretBytes};
use iced::Task;

use crate::app::{App, Layer, LayerId, Message};

use super::{ProfileForm, ProfilesMsg};

impl App {
    pub(super) fn probe_local_models(&mut self, owner: LayerId) -> Task<Message> {
        if self.layers.focus_key() != Some(owner) || self.layers.profile_owner() != Some(owner) {
            return Task::none();
        }
        let Some(form) = self.layers.profiles() else {
            return Task::none();
        };
        if !form.wizard
            || form.kind != Some(ProviderKind::OpenAi)
            || !form.local_server
            || form.local_probe_asked.is_some()
        {
            return Task::none();
        }
        let Some(master) = form.target(&self.model) else {
            return Task::none();
        };
        if !self.profile_master_ready(Some(master)) {
            return Task::none();
        }
        let base_url = form.base_url.trim().to_owned();
        let secret = (!form.secret.is_blank())
            .then(|| SecretBytes::new(form.secret.expose().trim().as_bytes().to_vec()));
        let asked = self.submit_id(Intent::ProbeLocalModels {
            master,
            base_url,
            secret,
        });
        if let Some(Layer::Profiles(form)) = self.layers.layer_mut(owner) {
            form.local_probe_asked = asked;
            form.local_probe_result = None;
            form.local_probe_failed = asked.is_none();
        }
        Task::none()
    }

    pub(super) fn local_probe_event(&mut self, event: &client_state::view::ClientEvent) -> bool {
        let client_state::view::ClientEvent::Intent { id, status, .. } = event else {
            return false;
        };
        let Some(owner) = self.layers.iter().rev().find_map(|layer| {
            let Layer::Profiles(form) = layer else {
                return None;
            };
            (form.local_probe_asked == Some(*id)).then(|| self.layers.id_of(layer))?
        }) else {
            return false;
        };
        let Some(Layer::Profiles(form)) = self.layers.layer_mut(owner) else {
            return false;
        };
        let mut only = None;
        match status {
            IntentStatus::Queued => return true,
            IntentStatus::Completed(IntentReply::ProbedLocalModels(result)) => {
                form.local_probe_asked = None;
                form.local_probe_result = Some((**result).clone());
                form.local_probe_failed = false;
                if let [model] = result.models.as_slice()
                    && form.model.trim().is_empty()
                {
                    only = Some(model.clone());
                }
            }
            IntentStatus::Completed(_)
            | IntentStatus::Failed(_)
            | IntentStatus::Conflict(_)
            | IntentStatus::Uncertain => {
                form.local_probe_asked = None;
                form.local_probe_result = None;
                form.local_probe_failed = true;
            }
        }
        if let Some(model) = only {
            form.apply(ProfilesMsg::LocalModel(model));
            self.profile_defaults();
        }
        true
    }
}

impl ProfileForm {
    pub(super) fn clear_local_probe(&mut self) {
        self.local_probe_asked = None;
        self.local_probe_result = None;
        self.local_probe_failed = false;
    }
}

impl App {
    pub(super) fn use_saved_suggestion(&mut self, owner: LayerId, model: &str) -> Task<Message> {
        if self.layers.focus_key() != Some(owner) {
            return Task::none();
        }
        let Some(Layer::Profiles(form)) = self.layers.layer(owner) else {
            return Task::none();
        };
        let Some(profile) = form.local_saved_profile.clone() else {
            return Task::none();
        };
        let Some(check) = self.current_saved_local_check(form) else {
            return Task::none();
        };
        if !check.result.as_ref().is_some_and(|result| {
            result.status == client_state::view::LocalModelListStatus::Listed
                && !result.models.iter().any(|row| row.id == profile.model)
                && result.models.iter().any(|row| row.id == model)
        }) {
            return Task::none();
        }
        let reported = check
            .result
            .as_ref()
            .and_then(|result| result.models.iter().find(|row| row.id == model))
            .and_then(client_state::view::LocalModelView::context_window)
            .filter(|_| form.use_reported_context);
        let Some(Layer::Profiles(form)) = self.layers.layer_mut(owner) else {
            return Task::none();
        };
        form.acknowledge(&profile);
        form.retarget(reported, |form| form.model = model.to_owned());
        form.name_typed = true;
        form.local_saved_profile = None;
        form.local_model_check = None;
        form.sync();
        self.save_profile(owner)
    }

    pub(super) fn replace_saved_local_key(&mut self, owner: LayerId) -> Task<Message> {
        if self.layers.focus_key() != Some(owner) {
            return Task::none();
        }
        let Some(Layer::Profiles(form)) = self.layers.layer(owner) else {
            return Task::none();
        };
        let Some(profile) = form.local_saved_profile.clone() else {
            return Task::none();
        };
        let auth_failed = self.current_saved_local_check(form).is_some_and(|check| {
            check.result.as_ref().is_some_and(|result| {
                result.status == client_state::view::LocalModelListStatus::AuthenticationFailed
            })
        });
        if !auth_failed {
            return Task::none();
        }
        let Some(Layer::Profiles(form)) = self.layers.layer_mut(owner) else {
            return Task::none();
        };
        form.acknowledge(&profile);
        form.local_saved_profile = None;
        form.local_model_check = None;
        form.key_only = true;
        form.replace_key = true;
        form.secret = crate::connection::SecretText::default();
        form.sync();
        form.flow.show(
            form.steps
                .iter()
                .position(|step| *step == super::Step::Connection)
                .unwrap_or(0),
        );
        iced::widget::operation::focus("profile-api-key")
    }
}
