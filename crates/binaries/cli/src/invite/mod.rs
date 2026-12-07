//! Invite input: a `hn-code://pair?…` URI, or the key/endpoint/id flags plus a code,
//! both checked by [`InviteParts::parse`].
use crate::prelude::*;

use std::fmt::Write as _;

use client_runtime::{Invite, MasterKey};
use client_state::re_exports::InviteId;
use client_state::view::{DeviceKind, InviteParts};
use zeroize::Zeroizing;

/// Parses an invite URI.
///
/// # Errors
///
/// [`ErrorKind::Usage`] naming the first missing or malformed parameter; the
/// message never contains the code.
pub(crate) fn from_uri(uri: &str) -> Result<InviteParts, Error> {
    InviteParts::parse(uri).map_err(|error| cli_err!(Usage, error.message().to_owned(), error))
}

/// Builds an invite from flags plus a code read separately, by encoding them
/// as the URI [`from_uri`] reads.
///
/// # Errors
///
/// As [`from_uri`].
pub(crate) fn from_parts(
    key: &str,
    invite_id: InviteId,
    endpoints: &[String],
    code: &str,
) -> Result<InviteParts, Error> {
    // Sized up front so no reallocation leaves a copy of the code behind.
    let encoded: usize = [key, code]
        .into_iter()
        .chain(endpoints.iter().map(String::as_str))
        .map(|value| value.len() * 3 + 16)
        .sum();
    let mut uri = Zeroizing::new(String::with_capacity(encoded + 64));
    let _infallible = write!(uri, "hn-code://pair?invite={invite_id}&key=");
    encode(&mut uri, key);
    uri.push_str("&code=");
    encode(&mut uri, code);
    for endpoint in endpoints {
        uri.push_str("&endpoint=");
        encode(&mut uri, endpoint);
    }
    from_uri(&uri)
}

/// The invite for the runtime. `label` overrides the invite's own; without
/// either the master's short id is the label.
pub(crate) fn into_invite(
    parts: &InviteParts,
    label: Option<String>,
    device_name: String,
) -> Invite {
    let label = label
        .or_else(|| parts.label().map(str::to_owned))
        .unwrap_or_else(|| parts.master().to_short_string());
    Invite {
        master_key: MasterKey::from_bytes(*parts.master_key()),
        label,
        endpoints: parts.endpoints().to_vec(),
        ticket: parts.ticket(device_name, DeviceKind::Cli),
    }
}

/// Percent-encodes every byte but unreserved ones, so no value adds a parameter.
fn encode(uri: &mut String, value: &str) {
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            uri.push(char::from(byte));
        } else {
            // Writing to a String cannot fail.
            let _infallible = write!(uri, "%{byte:02X}");
        }
    }
}
