//! Replacing a stored profile's API key. The key is sent once with
//! `SetProfileSecret` and cleared from the form on every submit.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{MasterId, ProfileId};
use client_state::view::{
    Intent, IntentFailure, IntentId, IntentReply, MasterPhase, Mutation, ProfileView, SecretBytes,
};
use iced::widget::{Space, button, column, container, row, text_input};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::connection::SecretText;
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
    pub(crate) sending: Option<IntentId>,
    issue: Option<RekeyIssue>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum RekeyIssue {
    Connect,
    UnknownProfile,
    Empty,
    Submit,
    Rejected(IntentFailure),
}

impl Rekey {
    pub(crate) fn new(master: MasterId, profile: ProfileId) -> Self {
        Self {
            master,
            profile,
            secret: SecretText::default(),
            sending: None,
            issue: None,
        }
    }

    pub(crate) fn issue_text(&self) -> Option<String> {
        self.issue.as_ref().map(|issue| match issue {
            RekeyIssue::Connect => "Connect to the master first".into(),
            RekeyIssue::UnknownProfile => {
                "That profile is no longer listed. Refresh the list.".into()
            }
            RekeyIssue::Empty => "Type the new API key".into(),
            RekeyIssue::Submit => "The key was not sent. Try again.".into(),
            RekeyIssue::Rejected(failure) => format!(
                "The key was not replaced. {}",
                crate::errors::human_failure(failure)
            ),
        })
    }
}

impl App {
    pub(super) fn rekey_submit(&mut self) {
        let Some(rekey) = self.layers.rekey_mut() else {
            return;
        };
        if rekey.sending.is_some() {
            return;
        }
        let (master, profile) = (rekey.master, rekey.profile);
        let ready = self
            .model
            .master(master)
            .is_some_and(|m| m.phase == MasterPhase::Ready);
        let known = self
            .catalog
            .offers
            .get(&master)
            .is_some_and(|o| o.profiles.iter().any(|p| *p.id.id() == profile));
        let key = rekey.secret.expose().trim();
        rekey.issue = if key.is_empty() {
            Some(RekeyIssue::Empty)
        } else if !ready || self.sink.is_none() {
            Some(RekeyIssue::Connect)
        } else if !known {
            Some(RekeyIssue::UnknownProfile)
        } else {
            None
        };
        if rekey.issue.is_some() {
            return;
        }
        let secret = SecretBytes::new(key.as_bytes().to_vec());
        let intent = Intent::Mutate(Mutation::SetProfileSecret {
            master,
            profile,
            secret,
        });
        let id = self.submit_id(intent);
        if let Some(rekey) = self.layers.rekey_mut() {
            rekey.sending = id;
            rekey.issue = id.is_none().then_some(RekeyIssue::Submit);
        }
    }

    pub(super) fn rekey_reply(
        &mut self,
        id: IntentId,
        result: &Result<&IntentReply, IntentFailure>,
    ) -> bool {
        let Some(rekey) = self
            .layers
            .rekey()
            .filter(|rekey| rekey.sending == Some(id))
        else {
            return false;
        };
        if let Ok(IntentReply::Profile(profile, _)) = result
            && profile.id == client_state::view::Q::new(rekey.master, rekey.profile)
        {
            self.update_rekeyed_profile(profile.id.master(), profile);
            self.layers.set_rekey(None);
            if let Some(form) = self.layers.profiles_mut() {
                form.note = Some(format!("Replaced the key of {}", profile.name));
            }
        } else if let Some(rekey) = self.layers.rekey_mut() {
            rekey.sending = None;
            rekey.issue = Some(RekeyIssue::Rejected(
                result
                    .as_ref()
                    .err()
                    .cloned()
                    .unwrap_or(IntentFailure::MalformedResponse),
            ));
        }
        true
    }

    fn update_rekeyed_profile(&mut self, master: MasterId, profile: &ProfileView) {
        let profiles = &mut self.catalog.offers.entry(master).or_default().profiles;
        if let Some(known) = profiles.iter_mut().find(|known| known.id == profile.id) {
            *known = profile.clone();
        }
    }

    pub(crate) fn profile_rekeyed(&mut self, master: MasterId, profile: &ProfileView) {
        self.update_rekeyed_profile(master, profile);
        self.profile_key_stored(profile);
    }

    pub(crate) fn rekey_failed(&mut self, failure: &IntentFailure) -> bool {
        self.phase_failure(failure)
    }
}

fn msg(m: ProfilesMsg) -> Message {
    Message::Profiles(m)
}

/// The new-key field under a profile, with Replace and Cancel.
pub(super) fn field<'a>(l: Look, rekey: &'a Rekey) -> Element<'a, Message> {
    let p = l.pal;
    let input = text_input("New API key", rekey.secret.expose())
        .id("profile-api-key")
        .secure(true)
        .on_input(|s| msg(ProfilesMsg::RekeySecret(SecretText::new(s))))
        .on_submit(msg(ProfilesMsg::RekeySubmit))
        .size(l.ui(13.0))
        .padding([4, 8])
        .style(theme::field(p));
    let ready = rekey.sending.is_none() && !rekey.secret.is_blank();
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

pub(crate) fn view<'a>(app: &'a App, l: Look, rekey: &'a Rekey) -> Element<'a, Message> {
    let p = l.pal;
    let profile = app.catalog.offers.get(&rekey.master).and_then(|o| {
        o.profiles
            .iter()
            .find(|profile| *profile.id.id() == rekey.profile)
    });
    let title = profile.map_or_else(
        || "Replace API key".into(),
        |profile| format!("Replace API key for {}", profile.name),
    );
    let status = rekey.issue_text();
    let content = column![
        l.label(title, 14.0, p.text),
        field(l, rekey),
        status.map(|detail| l.label(detail, 12.0, p.red)),
        rekey
            .sending
            .is_some()
            .then(|| l.label("Replacing the key…", 12.0, p.muted)),
    ]
    .spacing(8);
    let panel = container(content)
        .max_width(500)
        .padding(16)
        .style(theme::bordered(p, p.surface, theme::R_MD));
    container(panel)
        .center(Fill)
        .style(theme::flat(theme::alpha(p.bg, 0.55)))
        .into()
}
