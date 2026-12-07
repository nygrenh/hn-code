//! Devices and invites of one master (S3-2 §3.2).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module defines its own types"
)]
use crate::prelude::*;

use std::fmt;

use id_base::{DeviceId, InviteId, MasterId};
use time_base::Timestamp;

use super::codes::DeviceKind;
use super::connection::PairingSecret;
use super::session::Actor;

/// One device paired with a master, revoked ones included.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceInfoView {
    /// Fingerprint.
    pub id: DeviceId,
    /// Name.
    pub name: String,
    /// Kind given at pairing.
    pub kind: DeviceKind,
    /// When it paired.
    pub paired_at: Timestamp,
    /// The invite it paired with.
    pub paired_via: Option<InviteId>,
    /// Its last connection.
    pub last_seen: Timestamp,
    /// When it was revoked.
    pub revoked_at: Option<Timestamp>,
    /// Who revoked it.
    pub revoked_by: Option<Actor>,
    /// Whether it is the device of this connection.
    pub this_device: bool,
}

/// One invite, never its code.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InviteInfoView {
    /// The invite.
    pub id: InviteId,
    /// Label.
    pub label: String,
    /// Who created it.
    pub created_by: Actor,
    /// Expiry.
    pub expires_at: Timestamp,
    /// When it was used.
    pub used_at: Option<Timestamp>,
    /// The device it paired.
    pub used_by: Option<DeviceId>,
    /// Pairing attempts left.
    pub attempts_left: u8,
}

/// An invite's `hn-code://pair?…` link. It holds the code: Debug redacts it.
#[derive(Clone, Eq, PartialEq)]
pub struct InviteLink(String);

impl InviteLink {
    pub(crate) const fn new(link: String) -> Self {
        Self(link)
    }

    /// The link text, for showing to the user who asked for the invite.
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for InviteLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("InviteLink(<redacted>)")
    }
}

/// A new invite; the only view that carries a code. Never stored or cached.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreatedInvite {
    /// The invite.
    pub id: InviteId,
    /// The single-use code.
    pub code: PairingSecret,
    /// The master that issued it.
    pub master: MasterId,
    /// The master's static key, to pin.
    pub master_key: [u8; 32],
    /// Endpoints to reach it.
    pub endpoints: Vec<String>,
    /// Expiry.
    pub expires_at: Timestamp,
    /// The invite as a link.
    pub link: InviteLink,
}
