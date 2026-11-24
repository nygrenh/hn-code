//! Model profiles: each master's list, a form that adds one with its API key,
//! and replacing a stored profile's key.
//!
//! A key is typed into a secure field, moved into the intent on submit and
//! cleared from the form whatever the outcome; it is never shown or logged.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{MasterId, ProfileId};

use crate::connection::SecretText;
use crate::model::Model;
use crate::projects::MasterChoice;

pub(crate) use rekey::Rekey;
pub(crate) use view::view;

mod rekey;
mod update;
mod view;

/// Longest profile name, in bytes (the registry's name bound).
pub(crate) const MAX_PROFILE_NAME: usize = client_state::view::MAX_INVITE_LABEL;

/// The profile screen. `Debug` redacts the key.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ProfileForm {
    /// The master to add to; `None` picks the only one.
    pub(crate) master: Option<MasterId>,
    /// Profile name.
    pub(crate) name: String,
    /// Provider kind.
    pub(crate) provider: String,
    /// Model.
    pub(crate) model: String,
    /// Custom base URL; blank means the provider default.
    pub(crate) base_url: String,
    /// API key; blank stores none.
    pub(crate) secret: SecretText,
    /// The last outcome shown under the form.
    pub(crate) note: Option<String>,
    /// Whether an add waits on the master.
    pub(crate) adding: bool,
    /// A stored profile's key being replaced.
    pub(crate) rekey: Option<Rekey>,
}

/// Profile screen events.
#[derive(Clone, Debug)]
pub(crate) enum ProfilesMsg {
    Open,
    Close,
    Master(MasterChoice),
    Name(String),
    Provider(String),
    Model(String),
    BaseUrl(String),
    Secret(SecretText),
    Submit,
    /// Reads a master's profiles and modes again.
    Refresh(MasterId),
    /// Starts replacing a profile's key.
    RekeyStart(MasterId, ProfileId),
    /// The new key changed.
    RekeySecret(SecretText),
    /// Sends the new key.
    RekeySubmit,
    /// Drops the replacement and its key.
    RekeyCancel,
}

/// A form that passed the local checks.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Checked {
    pub(crate) master: MasterId,
    pub(crate) name: String,
    pub(crate) provider: String,
    pub(crate) model: String,
    pub(crate) base_url: Option<String>,
}

impl ProfileForm {
    /// The master a profile goes to.
    pub(crate) fn target(&self, model: &Model) -> Option<MasterId> {
        self.master.or(match model.masters.as_slice() {
            [only] => Some(only.id),
            _ => None,
        })
    }

    /// The fields to send, or why they cannot be sent.
    pub(crate) fn check(&self, model: &Model) -> Result<Checked, &'static str> {
        let master = self.target(model).ok_or("Choose a master")?;
        let name = self.name.trim();
        if name.is_empty() || name.len() > MAX_PROFILE_NAME {
            return Err("The name must be 1 to 64 bytes");
        }
        let provider = self.provider.trim();
        let model_name = self.model.trim();
        if provider.is_empty() || model_name.is_empty() {
            return Err("Provider and model are required");
        }
        let base_url = self.base_url.trim();
        if !(base_url.is_empty()
            || base_url.starts_with("https://")
            || base_url.starts_with("http://"))
        {
            return Err("The base URL must start with http:// or https://");
        }
        Ok(Checked {
            master,
            name: name.to_owned(),
            provider: provider.to_owned(),
            model: model_name.to_owned(),
            base_url: (!base_url.is_empty()).then(|| base_url.to_owned()),
        })
    }
}
