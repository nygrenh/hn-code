//! Replacing a stored profile's API key. The key is sent once with
//! `SetProfileSecret` and cleared from the form on every submit.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{MasterId, ProfileId};
use client_state::view::{Intent, IntentFailure, MasterPhase, Mutation, ProfileView, SecretBytes};
use iced::widget::{Space, button, row, text_input};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::connection::SecretText;
use crate::projects::Tracked;
use crate::theme;
use crate::ui::Look;

use super::ProfilesMsg;

/// A key replacement in progress. `Debug` redacts the key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Rekey {
    /// The master.
    pub(crate) master: MasterId,
    /// The profile.
    pub(crate) profile: ProfileId,
    /// The new key.
    pub(crate) secret: SecretText,
    /// Whether a replacement waits on the master.
    pub(crate) sending: bool,
}

impl App {
    /// Sends the typed key; it stays in the field until the master stored it.
    pub(super) fn rekey_submit(&mut self) {
        let Some(form) = &mut self.profiles else {
            return;
        };
        let Some(rekey) = &mut form.rekey else {
            return;
        };
        if rekey.sending {
            return;
        }
        let typed = rekey.secret.clone();
        let (master, profile) = (rekey.master, rekey.profile);
        let ready = self
            .model
            .master(master)
            .is_some_and(|m| matches!(m.phase, MasterPhase::Ready));
        let known = self
            .catalog
            .offers
            .get(&master)
            .is_some_and(|o| o.profiles.iter().any(|p| *p.id.id() == profile));
        let key = typed.expose().trim();
        let refused = if key.is_empty() {
            Some("Type the new API key")
        } else if !ready || self.sink.is_none() {
            Some("Connect to the master first")
        } else if !known {
            Some("That profile is no longer listed; refresh the list")
        } else {
            None
        };
        if let Some(why) = refused {
            form.note = Some(why.into());
            return;
        }
        let secret = SecretBytes::new(key.as_bytes().to_vec());
        let set = Mutation::SetProfileSecret {
            master,
            profile,
            secret,
        };
        let sent = self.catalog_submit(Intent::Mutate(set), Tracked::ProfileSecret(master));
        if let Some(form) = &mut self.profiles {
            if let Some(rekey) = &mut form.rekey {
                rekey.sending = sent;
            }
            form.note = Some(if sent {
                "Replacing the key…".into()
            } else {
                "The key was not sent; try again".into()
            });
        }
    }

    /// Lists the profile the master updated; closes the replacement from the
    /// list, or advances the wizard's key phase.
    pub(crate) fn profile_rekeyed(&mut self, master: MasterId, profile: &ProfileView) {
        let profiles = &mut self.catalog.offers.entry(master).or_default().profiles;
        if let Some(known) = profiles.iter_mut().find(|known| known.id == profile.id) {
            *known = profile.clone();
        }
        let Some(form) = &mut self.profiles else {
            return;
        };
        if form.rekey.as_ref().is_some_and(|r| r.sending) {
            form.rekey = None;
            form.note = Some(format!("Replaced the key of {}", profile.name));
        } else {
            self.profile_key_stored(profile);
        }
    }

    /// Shows why the master refused; the typed key stays.
    pub(crate) fn rekey_failed(&mut self, failure: &IntentFailure) -> bool {
        let Some(form) = &mut self.profiles else {
            return false;
        };
        match &mut form.rekey {
            Some(rekey) if rekey.sending => {
                rekey.sending = false;
                form.note = Some(format!(
                    "The key was not replaced. {}",
                    crate::errors::human_failure(failure)
                ));
                true
            }
            _ => self.phase_failure(failure),
        }
    }
}

fn msg(m: ProfilesMsg) -> Message {
    Message::Profiles(m)
}

/// The new-key field under a profile, with Replace and Cancel.
pub(super) fn field<'a>(l: Look, rekey: &'a Rekey) -> Element<'a, Message> {
    let p = l.pal;
    let input = text_input("New API key", rekey.secret.expose())
        .secure(true)
        .on_input(|s| msg(ProfilesMsg::RekeySecret(SecretText::new(s))))
        .on_submit(msg(ProfilesMsg::RekeySubmit))
        .size(l.ui(13.0))
        .padding([4, 8])
        .style(theme::field(p));
    let ready = !rekey.sending && !rekey.secret.is_blank();
    let replace = button(l.label("Replace", 12.0, if ready { p.text } else { p.faint }))
        .padding([3, 10])
        .style(theme::outline(p))
        .on_press_maybe(ready.then(|| msg(ProfilesMsg::RekeySubmit)));
    let cancel = button(l.label("Cancel", 12.0, p.muted))
        .padding([3, 10])
        .style(theme::outline(p))
        .on_press(msg(ProfilesMsg::RekeyCancel));
    row![input, Space::new().width(4), replace, cancel]
        .spacing(4)
        .align_y(Center)
        .width(Fill)
        .into()
}
