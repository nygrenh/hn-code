//! A pasted `hn-code://pair?…` invite, checked locally before anything is sent.
//!
//! Parameters: `key` (64 hex digits, the master's static key), `invite` (UUID),
//! `code` (32 hex digits; `-` and spaces allowed), `endpoint` (percent-encoded,
//! repeatable), optional `label` and `master` (64 hex digits, checked against
//! `key`). Unknown parameters are ignored.
use crate::prelude::*;

use std::fmt;
use std::str::FromStr;

use id_base::{InviteId, MasterId};

use super::codes::DeviceKind;
use super::connection::{PairingSecret, PairingTicket};

const SCHEME: &str = "hn-code://pair?";
/// Most endpoints an invite carries (S3-2 §3.2).
pub const MAX_INVITE_ENDPOINTS: usize = 8;
/// Longest invite label, in bytes.
pub const MAX_INVITE_LABEL: usize = protocol::MAX_NAME;

/// A parsed invite link. Its `Debug` shows no code.
#[derive(Clone, Eq, PartialEq)]
pub struct InviteParts {
    master_key: [u8; 32],
    master: MasterId,
    invite_id: InviteId,
    code: PairingSecret,
    endpoints: Vec<String>,
    label: Option<String>,
}

impl InviteParts {
    /// Parses an invite link; surrounding whitespace is ignored.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Invalid`] naming the first bad part: `uri` for a missing
    /// scheme or a link over [`protocol::MAX_INVITE_URI`] bytes, else the
    /// parameter (`key`, `master`, `invite`, `code`, `endpoint`, `label`) that is
    /// missing, repeated, malformed or out of bounds. No message or source
    /// carries the code.
    pub fn parse(uri: &str) -> Result<Self, Error> {
        let uri = uri.trim();
        if uri.len() > protocol::MAX_INVITE_URI {
            return Err(invalid("uri", "invite link is too long"));
        }
        let query = uri
            .strip_prefix(SCHEME)
            .ok_or_else(|| invalid("uri", "invite must start with hn-code://pair?"))?;
        let mut parts = Parsed::default();
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (name, raw) = pair.split_once('=').unwrap_or((pair, ""));
            let Some(field) = Field::of(name) else {
                continue;
            };
            let value = percent_decode(raw).ok_or_else(|| {
                invalid(
                    field.name(),
                    "invite parameter is not valid percent-encoding",
                )
            })?;
            parts.take(field, value)?;
        }
        parts.finish()
    }

    /// The master's static key, to pin.
    pub const fn master_key(&self) -> &[u8; 32] {
        &self.master_key
    }

    /// The master's identity, derived from [`Self::master_key`].
    pub const fn master(&self) -> MasterId {
        self.master
    }

    /// The invite.
    pub const fn invite_id(&self) -> InviteId {
        self.invite_id
    }

    /// Endpoints to reach the master, 1..[`MAX_INVITE_ENDPOINTS`].
    pub fn endpoints(&self) -> &[String] {
        &self.endpoints
    }

    /// The label the invite suggests, 1..[`MAX_INVITE_LABEL`] bytes.
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    /// The pairing request this device sends to redeem the invite.
    pub fn ticket(&self, device_name: String, device_kind: DeviceKind) -> PairingTicket {
        PairingTicket {
            invite_id: self.invite_id,
            code: self.code,
            device_name,
            device_kind,
        }
    }
}

impl FromStr for InviteParts {
    type Err = Error;

    fn from_str(uri: &str) -> Result<Self, Error> {
        Self::parse(uri)
    }
}

impl fmt::Debug for InviteParts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("InviteParts")
            .field("master", &self.master)
            .field("invite_id", &self.invite_id)
            .field("code", &self.code)
            .field("endpoints", &self.endpoints)
            .field("label", &self.label)
            .finish()
    }
}

#[derive(Clone, Copy)]
enum Field {
    Key,
    Master,
    Invite,
    Code,
    Endpoint,
    Label,
}

impl Field {
    fn of(name: &str) -> Option<Self> {
        Some(match name {
            "key" => Self::Key,
            "master" => Self::Master,
            "invite" => Self::Invite,
            "code" => Self::Code,
            "endpoint" => Self::Endpoint,
            "label" => Self::Label,
            _ => return None,
        })
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Key => "key",
            Self::Master => "master",
            Self::Invite => "invite",
            Self::Code => "code",
            Self::Endpoint => "endpoint",
            Self::Label => "label",
        }
    }
}

#[derive(Default)]
struct Parsed {
    key: Option<[u8; 32]>,
    master: Option<MasterId>,
    invite_id: Option<InviteId>,
    code: Option<PairingSecret>,
    endpoints: Vec<String>,
    label: Option<String>,
}

impl Parsed {
    fn take(&mut self, field: Field, value: String) -> Result<(), Error> {
        let name = field.name();
        match field {
            Field::Key => {
                let key = serde_base::hex::decode_array::<32>(&value.trim().to_ascii_lowercase())
                    .map_err(|_error| invalid(name, "master key must be 64 hex digits"))?;
                once(&mut self.key, key, name)
            }
            Field::Master => {
                let master = value
                    .parse()
                    .map_err(|_error| invalid(name, "invite master must be 64 hex digits"))?;
                once(&mut self.master, master, name)
            }
            Field::Invite => {
                let invite = value
                    .parse()
                    .map_err(|_error| invalid(name, "invite id must be a uuid"))?;
                once(&mut self.invite_id, invite, name)
            }
            Field::Code => {
                let digits: String = value
                    .chars()
                    .filter(|ch| !matches!(ch, '-' | ' '))
                    .collect();
                // The source is dropped so no error chain can echo the code.
                let code = serde_base::hex::decode_array::<16>(&digits.to_ascii_lowercase())
                    .map_err(|_error| invalid(name, "pairing code must be 32 hex digits"))?;
                once(&mut self.code, PairingSecret::from_bytes(code), name)
            }
            Field::Endpoint => {
                if value.trim().is_empty() {
                    return Err(invalid(name, "invite endpoint is empty"));
                }
                if self.endpoints.len() >= MAX_INVITE_ENDPOINTS {
                    return Err(invalid(name, "invite has too many endpoints"));
                }
                self.endpoints.push(value);
                Ok(())
            }
            Field::Label => {
                if value.len() > MAX_INVITE_LABEL {
                    return Err(invalid(name, "invite label is too long"));
                }
                let label = Some(value).filter(|label| !label.trim().is_empty());
                match label {
                    Some(label) => once(&mut self.label, label, name),
                    None => Ok(()),
                }
            }
        }
    }

    fn finish(self) -> Result<InviteParts, Error> {
        let master_key = self.key.ok_or_else(|| missing("key"))?;
        let master = MasterId::from_static_pub(&master_key);
        if self.master.is_some_and(|named| named != master) {
            return Err(invalid("master", "invite master does not match its key"));
        }
        let invite_id = self.invite_id.ok_or_else(|| missing("invite"))?;
        let code = self.code.ok_or_else(|| missing("code"))?;
        if self.endpoints.is_empty() {
            return Err(missing("endpoint"));
        }
        Ok(InviteParts {
            master_key,
            master,
            invite_id,
            code,
            endpoints: self.endpoints,
            label: self.label,
        })
    }
}

/// Sets a single-valued parameter; a repeat is refused, not silently replaced.
fn once<T>(slot: &mut Option<T>, value: T, name: &'static str) -> Result<(), Error> {
    if slot.is_some() {
        return Err(invalid(name, "invite repeats a parameter"));
    }
    *slot = Some(value);
    Ok(())
}

fn invalid(field: &'static str, message: &'static str) -> Error {
    client_state_err!(Invalid { field }, message)
}

fn missing(field: &'static str) -> Error {
    client_state_err!(Invalid { field }, format!("invite has no {field}"))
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
