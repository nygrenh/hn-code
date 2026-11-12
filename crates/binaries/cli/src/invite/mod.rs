//! Invite input: a `tau://pair?…` URI, or the key/endpoint/id flags plus a code.
//!
//! URI parameters: `key` (64 hex digits, the master's static key), `invite`
//! (UUID), `code` (32 hex digits), `endpoint` (percent-encoded, repeatable),
//! optional `label` and `master` (64 hex digits, checked against `key`).
//! Unknown parameters are ignored.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_runtime::{Invite, MasterKey};
use client_state::re_exports::InviteId;
use client_state::view::{DeviceKind, PairingSecret, PairingTicket};

const SCHEME: &str = "tau://pair?";
/// Most endpoints an invite carries (S3-2 §3.2).
const MAX_ENDPOINTS: usize = 8;

/// A parsed invite. `Debug` shows no code: [`PairingSecret`] is redacted.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct InviteInput {
    pub(crate) key: MasterKey,
    pub(crate) invite_id: InviteId,
    pub(crate) code: PairingSecret,
    pub(crate) endpoints: Vec<String>,
    pub(crate) label: Option<String>,
}

impl InviteInput {
    /// Parses an invite URI.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Usage`] naming the first missing or malformed parameter;
    /// the message never contains the code.
    pub(crate) fn from_uri(uri: &str) -> Result<Self, Error> {
        let query = uri
            .trim()
            .strip_prefix(SCHEME)
            .ok_or_else(|| cli_err!(Usage, "invite must start with tau://pair?"))?;
        let mut key = None;
        let mut master = None;
        let mut invite_id = None;
        let mut code = None;
        let mut endpoints = Vec::new();
        let mut label = None;
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (name, raw) = pair.split_once('=').unwrap_or((pair, ""));
            let value = percent_decode(raw).ok_or_else(|| {
                cli_err!(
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
                "label" => label = Some(value),
                _ => {}
            }
        }
        let key = key.ok_or_else(|| missing("key"))?;
        if master.is_some_and(|master| master != key.master_id()) {
            return Err(cli_err!(Usage, "invite master does not match its key"));
        }
        let input = Self {
            key,
            invite_id: invite_id.ok_or_else(|| missing("invite"))?,
            code: code.ok_or_else(|| missing("code"))?,
            endpoints,
            label,
        };
        input.check_endpoints()?;
        Ok(input)
    }

    /// Builds an invite from flags plus a code read separately.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Usage`] for a malformed key or code, or no endpoint.
    pub(crate) fn from_parts(
        key: &str,
        invite_id: InviteId,
        endpoints: Vec<String>,
        code: &str,
    ) -> Result<Self, Error> {
        let input = Self {
            key: parse_key(key)?,
            invite_id,
            code: parse_code(code)?,
            endpoints,
            label: None,
        };
        input.check_endpoints()?;
        Ok(input)
    }

    /// The invite for the runtime. `label` overrides the invite's own.
    pub(crate) fn into_invite(self, label: Option<String>, device_name: String) -> Invite {
        let label = label
            .or(self.label)
            .unwrap_or_else(|| self.key.master_id().to_short_string());
        Invite {
            master_key: self.key,
            label,
            endpoints: self.endpoints,
            ticket: PairingTicket {
                invite_id: self.invite_id,
                code: self.code,
                device_name,
                device_kind: DeviceKind::Cli,
            },
        }
    }

    fn check_endpoints(&self) -> Result<(), Error> {
        if self.endpoints.is_empty() {
            return Err(missing("endpoint"));
        }
        if self.endpoints.len() > MAX_ENDPOINTS {
            return Err(cli_err!(Usage, "invite has too many endpoints"));
        }
        Ok(())
    }
}

fn missing(name: &str) -> Error {
    cli_err!(Usage, format!("invite has no {name}"))
}

fn parse_key(text: &str) -> Result<MasterKey, Error> {
    serde_base::hex::decode_array::<32>(&text.trim().to_ascii_lowercase())
        .map(MasterKey::from_bytes)
        .map_err(|error| cli_err!(Usage, "master key must be 64 hex digits", error))
}

fn parse_master(text: &str) -> Result<MasterId, Error> {
    text.parse()
        .map_err(|error| cli_err!(Usage, "invite master must be 64 hex digits", error))
}

fn parse_invite_id(text: &str) -> Result<InviteId, Error> {
    text.parse()
        .map_err(|error| cli_err!(Usage, "invite id must be a UUID", error))
}

/// 32 hex digits; dashes and spaces are allowed for readability.
fn parse_code(text: &str) -> Result<PairingSecret, Error> {
    let digits: String = text.chars().filter(|ch| !matches!(ch, '-' | ' ')).collect();
    serde_base::hex::decode_array::<16>(&digits.to_ascii_lowercase())
        .map(PairingSecret::from_bytes)
        .map_err(|_malformed| cli_err!(Usage, "pairing code must be 32 hex digits"))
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
