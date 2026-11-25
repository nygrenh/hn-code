//! Loading a listed profile into the form, and the outcomes of adds and edits.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Instant;

use client_state::re_exports::{MasterId, ProfileId};
use client_state::view::{IntentFailure, ProfileView};

use crate::app::App;

use super::{Editing, ParamsDraft, ProfileForm, RoutingDraft};

impl ProfileForm {
    /// A form editing `profile`; the rest of the screen state is kept.
    fn editing(&self, profile: &ProfileView) -> Self {
        let routing = profile
            .provider
            .openrouter()
            .map(RoutingDraft::from)
            .unwrap_or_default();
        Self {
            master: Some(profile.id.master()),
            editing: Some(Editing {
                original: profile.clone(),
            }),
            name: profile.name.clone(),
            kind: Some(profile.provider.kind()),
            model: profile.model.clone(),
            base_url: profile.base_url.clone().unwrap_or_default(),
            params: ParamsDraft::from(&profile.params),
            routing,
            ..Self::default()
        }
    }
}

impl App {
    /// Loads a listed profile into the form.
    pub(super) fn profile_edit_start(&mut self, master: MasterId, profile: ProfileId) {
        let listed = self
            .catalog
            .offers
            .get(&master)
            .and_then(|o| o.profiles.iter().find(|p| *p.id.id() == profile))
            .cloned();
        let Some(form) = &mut self.profiles else {
            return;
        };
        let Some(listed) = listed else {
            form.note = Some("Unknown profile; refresh the list".into());
            return;
        };
        *form = ProfileForm {
            step: Some(super::SetupStep::Provider),
            rekey: form.rekey.take(),
            ..form.editing(&listed)
        };
        if form.is_openrouter() {
            form.search.schedule(Instant::now());
        }
    }

    /// Lists a profile the master added and resets the form for another.
    pub(crate) fn profile_added(&mut self, master: MasterId, profile: &ProfileView) {
        let profiles = &mut self.catalog.offers.entry(master).or_default().profiles;
        profiles.retain(|known| known.id != profile.id);
        profiles.push(profile.clone());
        if let Some(form) = &mut self.profiles {
            *form = ProfileForm {
                offer_session: form.first_session,
                step: Some(super::SetupStep::Provider),
                master: form.master,
                note: Some(format!("Added {}", profile.name)),
                rekey: form.rekey.take(),
                ..ProfileForm::default()
            };
        }
    }

    /// Lists the edited profile and keeps it in the form for further edits.
    pub(crate) fn profile_updated(&mut self, master: MasterId, profile: &ProfileView) {
        let profiles = &mut self.catalog.offers.entry(master).or_default().profiles;
        match profiles.iter_mut().find(|known| known.id == profile.id) {
            Some(known) => *known = profile.clone(),
            None => profiles.push(profile.clone()),
        }
        if let Some(form) = &mut self.profiles {
            *form = ProfileForm {
                step: Some(super::SetupStep::Provider),
                note: Some(format!("Saved {}", profile.name)),
                rekey: form.rekey.take(),
                search: std::mem::take(&mut form.search),
                routing_open: form.routing_open,
                ..form.editing(profile)
            };
        }
    }

    /// Shows why an edit was refused; the typed changes stay for a retry.
    pub(crate) fn update_failed(&mut self, failure: &IntentFailure) -> bool {
        let Some(form) = &mut self.profiles else {
            return false;
        };
        form.adding = false;
        form.note = Some(match failure {
            IntentFailure::Conflict(_) => {
                "Changed elsewhere; refresh the list and edit again".into()
            }
            other => format!("Changes not saved: {other}"),
        });
        true
    }
}
