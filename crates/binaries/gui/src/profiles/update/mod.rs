//! Profile screen events.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Instant;

use client_state::view::CatalogRefresh;

use crate::app::App;
use crate::connection::SecretText;

use super::{ProfileForm, ProfilesMsg};

impl App {
    /// Applies a profile screen event.
    pub(crate) fn profiles_update(&mut self, message: ProfilesMsg) {
        match message {
            ProfilesMsg::FirstSession => {
                if self.profiles.as_ref().is_some_and(|f| f.offer_session) {
                    let master = self.profiles.as_ref().and_then(|f| f.master);
                    self.profiles = None;
                    self.wizard_update(crate::projects::wizard::WizardMsg::Open(
                        crate::projects::wizard::Kind::Project,
                    ));
                    if let Some(w) = &mut self.catalog.wizard {
                        w.master = master;
                        w.profile = master
                            .and_then(|m| self.catalog.offers.get(&m))
                            .and_then(|o| o.profiles.first())
                            .map(|p| {
                                crate::projects::ProfileChoice::Profile(*p.id.id(), p.name.clone())
                            });
                    }
                }
                return;
            }
            ProfilesMsg::Open => {
                self.profiles.get_or_insert_with(|| ProfileForm {
                    step: Some(super::SetupStep::Provider),
                    ..Default::default()
                });
                return;
            }
            ProfilesMsg::Refresh(master) => return self.refresh_offers(master),
            ProfilesMsg::Tick(now) => return self.models_tick(now),
            ProfilesMsg::RefreshModels => {
                return self.models_request(CatalogRefresh::Refresh, false);
            }
            ProfilesMsg::MoreModels => return self.models_request(CatalogRefresh::Cached, true),
            ProfilesMsg::Submit => return self.profile_submit(),
            ProfilesMsg::Next
                if self
                    .profiles
                    .as_ref()
                    .is_some_and(|form| form.step.is_none()) =>
            {
                return self.profile_submit();
            }
            ProfilesMsg::RekeySubmit => return self.rekey_submit(),
            ProfilesMsg::EditStart(master, profile) => {
                return self.profile_edit_start(master, profile);
            }
            _ => {}
        }
        let Some(form) = &mut self.profiles else {
            return;
        };
        // Edits that change what the catalogue is searched for.
        let mut search = false;
        match message {
            ProfilesMsg::Close => self.profiles = None,
            ProfilesMsg::Master(choice) => {
                form.master = Some(choice.0);
                search = true;
            }
            ProfilesMsg::Next => form.next(&self.model),
            ProfilesMsg::Back => form.back(),
            ProfilesMsg::Advanced(open) => form.advanced = open,
            ProfilesMsg::Name(text) => form.name = text,
            ProfilesMsg::Kind(choice) if form.editing.is_none() => {
                form.kind = Some(choice.0);
                form.params.fit(choice.0);
                search = true;
            }
            ProfilesMsg::Model(text) => {
                form.model = text;
                search = true;
            }
            ProfilesMsg::BaseUrl(text) => form.base_url = text,
            ProfilesMsg::Secret(text) if form.editing.is_none() => form.secret = text,
            ProfilesMsg::Params(m) => form.params.apply(m),
            ProfilesMsg::Routing(m) => form.routing.apply(m),
            ProfilesMsg::RoutingOpen(open) => form.routing_open = open,
            ProfilesMsg::Browse(open) => {
                form.search.open = open;
                search = open && form.search.models.is_empty() && form.search.asked.is_none();
            }
            ProfilesMsg::AllModels(on) => {
                form.search.all_models = on;
                search = true;
            }
            ProfilesMsg::PickModel(id) => {
                if let Some(picked) = form.search.model(&id) {
                    form.params
                        .prefill(picked.context_length, picked.max_completion_tokens);
                }
                form.model = id;
                form.search.open = false;
                form.search.due = None;
            }
            ProfilesMsg::AddFallback(id) => form.routing.add_fallback(&id),
            ProfilesMsg::EditCancel => {
                *form = ProfileForm {
                    step: Some(super::SetupStep::Provider),
                    master: form.master,
                    rekey: form.rekey.take(),
                    ..ProfileForm::default()
                };
            }
            ProfilesMsg::RekeyStart(master, profile) => {
                form.rekey = Some(super::Rekey {
                    master,
                    profile,
                    secret: SecretText::default(),
                    sending: false,
                });
            }
            ProfilesMsg::RekeySecret(text) => {
                if let Some(rekey) = form.rekey.as_mut().filter(|r| !r.sending) {
                    rekey.secret = text;
                }
            }
            ProfilesMsg::RekeyCancel => form.rekey = None,
            _ => {}
        }
        if search
            && let Some(form) = &mut self.profiles
            && form.is_openrouter()
        {
            form.search.schedule(Instant::now());
        }
    }
}
