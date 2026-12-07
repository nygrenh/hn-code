//! Routes replies to the active profile form.
use crate::prelude::*;

use client_state::view::{Intent, IntentFailure, IntentId, IntentReply, Mutation};

use crate::app::App;

use super::ProfileAction;

impl App {
    pub(crate) fn profile_mutate(&mut self, mutation: Mutation, action: ProfileAction) -> bool {
        let id = self.submit_id(Intent::Mutate(mutation));
        if let Some(form) = &mut self.profiles {
            form.changing = id.map(|id| (id, action));
        }
        id.is_some()
    }

    pub(crate) fn profile_flow_reply(
        &mut self,
        id: IntentId,
        result: &Result<&IntentReply, IntentFailure>,
    ) -> bool {
        let Some(form) = &mut self.profiles else {
            return false;
        };
        if form.checking == Some(id) {
            let master = form.target(&self.model);
            if let (Some(master), Ok(IntentReply::Profiles { profiles, .. })) = (master, result) {
                self.catalog
                    .offers
                    .entry(master)
                    .or_default()
                    .profiles
                    .clone_from(profiles);
                self.profile_checked(true);
            } else {
                self.profile_checked(false);
            }
            return true;
        }
        if form.search.asked.is_some_and(|asked| asked.id == id) {
            match result {
                Ok(IntentReply::Models(page)) => self.models_reply(id, page),
                Ok(_) => form.search.asked = None,
                Err(failure) => self.models_failed(id, failure),
            }
            return true;
        }
        let Some((_, kind)) = form.changing.take_if(|(sent, _)| *sent == id) else {
            return false;
        };
        let failure = match result {
            Ok(IntentReply::Profile(profile, _)) => {
                match kind {
                    ProfileAction::Create => self.profile_added(profile.id.master(), profile),
                    ProfileAction::Save => self.profile_updated(profile.id.master(), profile),
                    ProfileAction::Key => self.profile_rekeyed(profile.id.master(), profile),
                }
                return true;
            }
            Ok(_) => IntentFailure::MalformedResponse,
            Err(failure) => failure.clone(),
        };
        match kind {
            ProfileAction::Create => {
                self.add_failed(&failure);
            }
            ProfileAction::Save => {
                self.update_failed(&failure);
            }
            ProfileAction::Key => {
                self.rekey_failed(&failure);
            }
        }

        true
    }
}
