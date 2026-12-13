//! Profile screen events.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Instant;

use client_state::view::CatalogRefresh;
use iced::Task;

use crate::app::{App, Message};
use crate::connection::SecretText;

use super::edit::EditMode;
use super::{ModelSearch, Picker, ProfileForm, ProfilesMsg, Step};

impl App {
    fn active_profile_owner(&self, owner: crate::app::LayerId) -> bool {
        self.layers.focus_key() == Some(owner) && self.layers.profile_owner() == Some(owner)
    }

    /// Applies a profile screen event.
    pub(crate) fn profiles_update(&mut self, message: ProfilesMsg) -> Task<Message> {
        let message = if let ProfilesMsg::InForm(owner, action) = message {
            if self.layers.focus_key() != Some(owner) || self.layers.profile_owner() != Some(owner)
            {
                return Task::none();
            }
            *action
        } else {
            message
        };
        match message {
            ProfilesMsg::Open => {
                self.profiles_open();
                return Task::none();
            }
            ProfilesMsg::Add(owner) if self.active_profile_owner(owner) => {
                let master = self.layers.profiles().and_then(|f| f.master);
                return self.profile_wizard_open(master);
            }
            ProfilesMsg::Close(owner) if self.active_profile_owner(owner) => {
                return self.cancel_form(owner);
            }
            ProfilesMsg::Save(owner) if self.active_profile_owner(owner) => {
                return self.save_profile(owner);
            }
            ProfilesMsg::Nav(nav) => return self.profiles_nav(nav),
            ProfilesMsg::Refresh(master) => {
                self.refresh_offers(master);
                return Task::none();
            }
            ProfilesMsg::CheckModels(owner, master, profile) => {
                return self.check_local_models(owner, master, profile);
            }
            ProfilesMsg::Tick(now) => {
                self.models_tick(now);
                return Task::none();
            }
            ProfilesMsg::RefreshModels(picker) => {
                self.models_request(picker, CatalogRefresh::Refresh, false);
                return Task::none();
            }
            ProfilesMsg::MoreModels(picker) => {
                self.models_request(picker, CatalogRefresh::Cached, true);
                return Task::none();
            }
            ProfilesMsg::RekeyStart(master, profile) => {
                return self.profile_edit_start(None, master, profile, EditMode::Key);
            }
            ProfilesMsg::RekeyFrom(owner, master, profile) => {
                return self.profile_edit_start(Some(owner), master, profile, EditMode::Key);
            }
            ProfilesMsg::EditStart(owner, master, profile) => {
                return self.profile_edit_start(Some(owner), master, profile, EditMode::Fields);
            }
            _ => {}
        }
        if let Some(form) = self.layers.profiles_mut() {
            form.apply(message);
        }
        self.profile_defaults();
        Task::none()
    }
}

impl ProfileForm {
    /// Applies an edit to the draft and schedules any affected catalogue search.
    fn apply(&mut self, message: ProfilesMsg) {
        let editing = self.editing.is_some();
        if self.submitting() || !self.wizard && !editing {
            return;
        }
        if self.key_only && !matches!(message, ProfilesMsg::Secret(_) | ProfilesMsg::ShowKey(_)) {
            return;
        }
        self.note = None;
        match message {
            ProfilesMsg::Master(choice) if !editing => {
                self.master = Some(choice.0);
                self.search = ModelSearch::default();
                self.fallback_search = ModelSearch::default();
            }
            ProfilesMsg::Name(text) => {
                self.name_typed = !text.trim().is_empty();
                self.name = text;
            }
            ProfilesMsg::Kind(choice) if !editing => {
                self.kind = Some(choice.0);
                self.params.fit(choice.0);
                self.search = ModelSearch::default();
                self.fallback_search = ModelSearch::default();
            }
            ProfilesMsg::Model(text) => {
                self.model = text;
                self.rename();
            }
            ProfilesMsg::Query(text) => {
                self.query = text;
                self.schedule_search(Picker::Primary);
            }
            ProfilesMsg::FallbackQuery(text) => {
                self.fallback_query = text;
                self.schedule_search(Picker::Fallback);
            }
            ProfilesMsg::Manual(open) => self.manual = open,
            ProfilesMsg::BaseUrl(text) => self.base_url = text,
            ProfilesMsg::Secret(text) => self.secret = text,
            ProfilesMsg::ShowKey(on) => self.show_key = on,
            ProfilesMsg::ReplaceKey(on) => {
                self.replace_key = on;
                if !on {
                    drop(self.secret.take());
                }
            }
            ProfilesMsg::Params(m) => self.params.apply(m),
            ProfilesMsg::Routing(m) => self.routing.apply(m),
            ProfilesMsg::Limits(open) => self.limits_open = open,
            ProfilesMsg::Advanced(open) => self.advanced = open,
            ProfilesMsg::AllModels(picker, on) => {
                self.search_mut(picker).all_models = on;
                self.schedule_search(picker);
            }
            ProfilesMsg::PickModel(id) => self.pick(&id),
            ProfilesMsg::AddFallback(id) => self.routing.add_fallback(&id),
            ProfilesMsg::RemoveFallback(id) => self.routing.remove_fallback(&id),
            _ => {}
        }
        self.sync();
    }

    fn schedule_search(&mut self, picker: Picker) {
        if self.is_openrouter() {
            let search = self.search_mut(picker);
            search.asked = None;
            search.next = None;
            search.schedule(Instant::now());
        }
    }

    /// Uses a catalogue model: fills its limits and reasoning choices.
    fn pick(&mut self, id: &str) {
        let Some(picked) = self.search.model(id).cloned() else {
            return;
        };
        self.params
            .prefill(picked.context_length, picked.max_completion_tokens);
        self.limits_from_catalogue = picked.context_length.is_some();
        self.model = picked.id.clone();
        self.picked = Some(picked);
        self.rename();
    }

    /// Names the profile after the model until the user types a name.
    fn rename(&mut self) {
        if !self.name_typed {
            self.name = self.derived_name();
        }
    }
}
