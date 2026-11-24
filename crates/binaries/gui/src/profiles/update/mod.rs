//! Profile screen events become `AddProfile` intents.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{Intent, Mutation, ProfileParams, ProfileView, SecretBytes};

use crate::app::App;
use crate::connection::SecretText;
use crate::projects::Tracked;

use super::{ProfileForm, ProfilesMsg};

impl App {
    /// Applies a profile screen event.
    pub(crate) fn profiles_update(&mut self, message: ProfilesMsg) {
        match message {
            ProfilesMsg::Open => {
                self.profiles.get_or_insert_with(ProfileForm::default);
                return;
            }
            ProfilesMsg::Refresh(master) => return self.refresh_offers(master),
            _ => {}
        }
        let Some(form) = &mut self.profiles else {
            return;
        };
        match message {
            ProfilesMsg::Open | ProfilesMsg::Refresh(_) => {}
            ProfilesMsg::Close => self.profiles = None,
            ProfilesMsg::Master(choice) => form.master = Some(choice.0),
            ProfilesMsg::Name(text) => form.name = text,
            ProfilesMsg::Provider(text) => form.provider = text,
            ProfilesMsg::Model(text) => form.model = text,
            ProfilesMsg::BaseUrl(text) => form.base_url = text,
            ProfilesMsg::Secret(text) => form.secret = text,
            ProfilesMsg::Submit => self.profile_submit(),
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
            ProfilesMsg::RekeySubmit => self.rekey_submit(),
            ProfilesMsg::RekeyCancel => form.rekey = None,
        }
    }

    /// Sends the form; the key leaves the form whether or not it is sent.
    fn profile_submit(&mut self) {
        let Some(form) = &mut self.profiles else {
            return;
        };
        let typed = form.secret.take();
        if form.adding {
            return;
        }
        let checked = match form.check(&self.model) {
            Ok(checked) => checked,
            Err(why) => {
                form.note = Some(format!("{why}; type the API key again"));
                return;
            }
        };
        let key = typed.expose().trim();
        let secret = (!key.is_empty()).then(|| SecretBytes::new(key.as_bytes().to_vec()));
        drop(typed);
        let add = Mutation::AddProfile {
            master: checked.master,
            name: checked.name,
            provider_kind: checked.provider,
            model: checked.model,
            base_url: checked.base_url,
            params: ProfileParams::default(),
            secret,
        };
        let sent = self.catalog_submit(Intent::Mutate(add), Tracked::AddProfile(checked.master));
        if let Some(form) = &mut self.profiles {
            form.adding = sent;
            form.note = Some(if sent {
                "Adding…".into()
            } else {
                "Profile not sent; type the API key again".into()
            });
        }
    }

    /// Lists a profile the master added and resets the form for another.
    pub(crate) fn profile_added(&mut self, master: MasterId, profile: &ProfileView) {
        let profiles = &mut self.catalog.offers.entry(master).or_default().profiles;
        profiles.retain(|known| known.id != profile.id);
        profiles.push(profile.clone());
        if let Some(form) = &mut self.profiles {
            *form = ProfileForm {
                master: form.master,
                note: Some(format!("Added {}", profile.name)),
                ..ProfileForm::default()
            };
        }
    }
}
