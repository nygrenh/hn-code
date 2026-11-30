//! Profile screen events.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Instant;

use client_state::view::CatalogRefresh;
use iced::Task;

use crate::app::{App, Message};
use crate::connection::SecretText;

use super::{ProfileForm, ProfilesMsg, Step};

impl App {
    /// Applies a profile screen event.
    pub(crate) fn profiles_update(&mut self, message: ProfilesMsg) -> Task<Message> {
        match message {
            ProfilesMsg::Open => {
                self.profiles_open();
                return Task::none();
            }
            ProfilesMsg::Add => {
                let master = self.profiles.as_ref().and_then(|f| f.master);
                return self.profile_wizard_open(master);
            }
            ProfilesMsg::Close => {
                self.profiles = None;
                return Task::none();
            }
            ProfilesMsg::Nav(nav) => return self.profiles_nav(nav),
            ProfilesMsg::Refresh(master) => {
                self.refresh_offers(master);
                return Task::none();
            }
            ProfilesMsg::Tick(now) => {
                self.models_tick(now);
                return Task::none();
            }
            ProfilesMsg::RefreshModels => {
                self.models_request(CatalogRefresh::Refresh, false);
                return Task::none();
            }
            ProfilesMsg::MoreModels => {
                self.models_request(CatalogRefresh::Cached, true);
                return Task::none();
            }
            ProfilesMsg::RekeySubmit => {
                self.rekey_submit();
                return Task::none();
            }
            ProfilesMsg::EditStart(master, profile) => {
                return self.profile_edit_start(master, profile);
            }
            _ => {}
        }
        let search = self.profiles.as_mut().is_some_and(|f| f.apply(message));
        self.profile_defaults();
        if search
            && let Some(form) = &mut self.profiles
            && form.is_openrouter()
        {
            form.search.schedule(Instant::now());
        }
        Task::none()
    }
}

impl ProfileForm {
    /// Applies an edit to the draft; true when the catalogue must be searched again.
    fn apply(&mut self, message: ProfilesMsg) -> bool {
        let editing = self.editing.is_some();
        // The draft changed, so closing it asks first.
        let draft = !matches!(
            message,
            ProfilesMsg::Close
                | ProfilesMsg::RekeyStart(..)
                | ProfilesMsg::RekeySecret(_)
                | ProfilesMsg::RekeyCancel
        );
        if self.wizard && draft {
            self.flow.touch();
        }
        let mut search = false;
        match message {
            ProfilesMsg::Master(choice) => self.master = Some(choice.0),
            ProfilesMsg::Name(text) => {
                self.name_typed = !text.trim().is_empty();
                self.name = text;
            }
            ProfilesMsg::Kind(choice) if !editing => {
                self.kind = Some(choice.0);
                self.params.fit(choice.0);
                search = true;
            }
            ProfilesMsg::Model(text) => {
                self.model = text;
                self.rename();
            }
            ProfilesMsg::Query(text) => {
                self.query = text;
                search = true;
            }
            ProfilesMsg::FallbackQuery(text) => {
                self.fallback_query = text;
                search = true;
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
            ProfilesMsg::AllModels(on) => {
                self.search.all_models = on;
                search = true;
            }
            ProfilesMsg::PickModel(id) => self.pick(&id),
            ProfilesMsg::AddFallback(id) => self.routing.add_fallback(&id),
            ProfilesMsg::RemoveFallback(id) => self.routing.remove_fallback(&id),
            ProfilesMsg::RekeyStart(master, profile) => {
                self.rekey = Some(super::Rekey {
                    master,
                    profile,
                    secret: SecretText::default(),
                    sending: false,
                });
            }
            ProfilesMsg::RekeySecret(text) => {
                if let Some(rekey) = self.rekey.as_mut().filter(|r| !r.sending) {
                    rekey.secret = text;
                }
            }
            ProfilesMsg::RekeyCancel => self.rekey = None,
            _ => {}
        }
        self.sync();
        search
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
