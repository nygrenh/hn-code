//! A pasted `tau://pair?…` invite, checked locally before anything is sent.
//!
//! Parameters as `tau masters add` reads them: `key` (64 hex digits), `invite`
//! (UUID), `code` (32 hex digits), `endpoint` (percent-encoded, repeatable),
//! optional `label` and `master` (checked against `key`). Unknown ones are ignored.
use crate::prelude::*;

use std::fmt;

use client_runtime::re_exports::MasterId;
use client_runtime::{Invite, MasterKey};
use client_state::re_exports::InviteId;
use client_state::view::{DeviceKind, PairingSecret, PairingTicket};

const SCHEME: &str = "tau://pair?";
/// Most endpoints an invite carries (S3-2 §3.2).
const MAX_ENDPOINTS: usize = 8;
/// Longest label or device name the registry accepts, in bytes.
const MAX_NAME: usize = 64;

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
    let query = uri
        .expose()
        .trim()
        .strip_prefix(SCHEME)
        .ok_or_else(|| gui_err!(Usage, "an invite starts with tau://pair?"))?;
    let mut key = None;
    let mut master = None;
    let mut invite_id = None;
    let mut code = None;
    let mut endpoints = Vec::new();
    let mut own_label = None;
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (name, raw) = pair.split_once('=').unwrap_or((pair, ""));
        let value = percent_decode(raw).ok_or_else(|| {
            gui_err!(
                Usage,
                format!("invite {name} is not valid percent-encoding")
            )
        })?;
        match name {
            "key" => key = Some(parse_key(&value)?),
            "master" => master = Some(parse_master(&value)?),
            "invite" => invite_id = Some(parse_invite_id(&value)?),
            "code" => code = Some(parse_code(&value)?),
            "endpoint" => endpoints.push(value),
            "label" => own_label = Some(value),
            _ => {}
        }
    }
    let key: MasterKey = key.ok_or_else(|| missing("key"))?;
    if master.is_some_and(|master| master != key.master_id()) {
        return Err(gui_err!(
            Usage,
            "the invite's master does not match its key"
        ));
    }
    let invite_id = invite_id.ok_or_else(|| missing("invite"))?;
    let code = code.ok_or_else(|| missing("code"))?;
    if endpoints.is_empty() {
        return Err(missing("endpoint"));
    }
    if endpoints.len() > MAX_ENDPOINTS {
        return Err(gui_err!(Usage, "the invite has too many endpoints"));
    }
    let label = Some(label.trim().to_owned())
        .filter(|label| !label.is_empty())
        .or(own_label)
        .unwrap_or_else(|| key.master_id().to_short_string());
    Ok(Invite {
        master_key: key,
        label: bounded(&label, "label")?,
        endpoints,
        ticket: PairingTicket {
            invite_id,
            code,
            device_name: bounded(device_name.trim(), "device name")?,
            device_kind: DeviceKind::Gui,
        },
    })
}

/// This device's default name: the host name, else `tau-gui`.
pub(crate) fn default_device_name() -> String {
    ["HOSTNAME", "COMPUTERNAME"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .map(|name| truncate(name.trim(), MAX_NAME))
        .find(|name| !name.is_empty())
        .unwrap_or_else(|| String::from("tau-gui"))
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

fn missing(name: &str) -> Error {
    gui_err!(Usage, format!("the invite has no {name}"))
}

fn parse_key(text: &str) -> Result<MasterKey, Error> {
    serde_base::hex::decode_array::<32>(&text.trim().to_ascii_lowercase())
        .map(MasterKey::from_bytes)
        .map_err(|error| gui_err!(Usage, "the master key must be 64 hex digits", error))
}

fn parse_master(text: &str) -> Result<MasterId, Error> {
    text.parse()
        .map_err(|error| gui_err!(Usage, "the invite's master must be 64 hex digits", error))
}

fn parse_invite_id(text: &str) -> Result<InviteId, Error> {
    text.parse()
        .map_err(|error| gui_err!(Usage, "the invite id must be a UUID", error))
}

/// 32 hex digits; dashes and spaces are allowed. The source is dropped so no
/// error chain can echo the code.
fn parse_code(text: &str) -> Result<PairingSecret, Error> {
    let digits: String = text.chars().filter(|ch| !matches!(ch, '-' | ' ')).collect();
    serde_base::hex::decode_array::<16>(&digits.to_ascii_lowercase())
        .map(PairingSecret::from_bytes)
        .map_err(|_malformed| gui_err!(Usage, "the pairing code must be 32 hex digits"))
}

/// Decodes `%XX` escapes and `+` as space; `None` for a broken escape or non-UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        match byte {
            b'%' => {
                let high = char::from(rest.next()?).to_digit(16)?;
                let low = char::from(rest.next()?).to_digit(16)?;
                bytes.push(u8::try_from(high * 16 + low).ok()?);
            }
            b'+' => bytes.push(b' '),
            other => bytes.push(other),
        }
    }
    String::from_utf8(bytes).ok()
}
