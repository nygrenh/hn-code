//! A pasted `hn-code://pair?…` invite, parsed by [`InviteParts`] before anything is sent.
use crate::prelude::*;

use std::fmt;

use client_runtime::{Invite, MasterKey};
use client_state::view::{DeviceKind, InviteParts, MAX_INVITE_LABEL};

/// Longest label or device name the registry accepts, in bytes.
const MAX_NAME: usize = MAX_INVITE_LABEL;

/// Text that may hold a pairing code: `Debug` shows only its length.
#[derive(Clone, Default, Eq, PartialEq)]
pub(crate) struct SecretText(String);

impl SecretText {
    pub(crate) const fn new(text: String) -> Self {
        Self(text)
    }

    /// The text, for the input field and the parser only.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }

    pub(crate) fn is_blank(&self) -> bool {
        self.0.trim().is_empty()
    }

    /// Empties the text and returns what it held.
    pub(crate) fn take(&mut self) -> Self {
        Self(std::mem::take(&mut self.0))
    }
}

impl fmt::Debug for SecretText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "SecretText(<{} bytes redacted>)", self.0.len())
    }
}

/// Builds the pairing request for a pasted invite.
///
/// `label` overrides the invite's own; blank means none. The device registers
/// as a GUI named `device_name`.
///
/// # Errors
///
/// [`ErrorKind::Usage`] naming the first missing or malformed part; the
/// message never contains the code.
pub(crate) fn parse(uri: &SecretText, label: &str, device_name: &str) -> Result<Invite, Error> {
    let parts = InviteParts::parse(uri.expose())
        .map_err(|error| gui_err!(Usage, error.to_string(), error))?;
    let key = MasterKey::from_bytes(*parts.master_key());
    let label = Some(label.trim())
        .filter(|label| !label.is_empty())
        .or(parts.label())
        .map_or_else(|| key.master_id().to_short_string(), str::to_owned);
    let device_name = bounded(device_name.trim(), "device name")?;
    Ok(Invite {
        master_key: key,
        label: bounded(&label, "label")?,
        endpoints: parts.endpoints().to_vec(),
        ticket: parts.ticket(device_name, DeviceKind::Gui),
    })
}

/// This device's default name: the host name, else `hn-code-gui`.
pub(crate) fn default_device_name() -> String {
    ["HOSTNAME", "COMPUTERNAME"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .map(|name| truncate(name.trim(), MAX_NAME))
        .find(|name| !name.is_empty())
        .unwrap_or_else(|| String::from("hn-code-gui"))
}

fn bounded(text: &str, what: &str) -> Result<String, Error> {
    if text.is_empty() || text.len() > MAX_NAME {
        return Err(gui_err!(
            Usage,
            format!("the {what} must be 1 to {MAX_NAME} bytes")
        ));
    }
    Ok(text.to_owned())
}

/// At most `max` bytes of `text`, cut at a character boundary.
fn truncate(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default().to_owned()
}
