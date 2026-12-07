//! The `hn-code://pair?…` invite link and its percent encoding.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::fmt;

use master_runtime::InviteCreated;

/// A `hn-code://pair?…` invite link. It carries the one-time code, so `Debug` redacts it.
#[derive(Clone, Eq, PartialEq)]
pub struct InviteLink(pub(super) String);

impl fmt::Debug for InviteLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("InviteLink(<redacted>)")
    }
}

impl InviteLink {
    /// The URI, in the format the `hn-code` CLI's invite parser reads.
    pub fn as_uri(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for InviteLink {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl From<InviteLink> for String {
    fn from(value: InviteLink) -> Self {
        value.0
    }
}

/// Builds the invite link of a first-run `create_invite`; `None` for a replay, which has
/// no code.
pub fn invite_link(created: &InviteCreated, endpoints: &[String]) -> Option<InviteLink> {
    let code = created.code.as_ref()?;
    let parts = created.invite.parts();
    let mut uri = format!(
        "hn-code://pair?key={}&invite={}&code={}",
        hex(&created.master_static_pub),
        parts.invite_id,
        hex(code.as_bytes()),
    );
    for endpoint in endpoints {
        uri.push_str("&endpoint=");
        uri.push_str(&percent_encode(endpoint));
    }
    if !parts.label.as_str().is_empty() {
        uri.push_str("&label=");
        uri.push_str(&percent_encode(parts.label.as_str()));
    }
    uri.push_str("&master=");
    uri.push_str(&hex(created.master_id.as_bytes()));
    Some(InviteLink(uri))
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(super) fn percent_encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

pub(super) fn percent_decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let high = char::from(rest.next()?).to_digit(16)?;
            let low = char::from(rest.next()?).to_digit(16)?;
            bytes.push(u8::try_from(high * 16 + low).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok()
}
