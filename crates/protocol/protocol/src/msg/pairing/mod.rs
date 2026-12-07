//! Pairing, invites and devices (0x01xx, S3-2 §3.2).
use crate::prelude::*;

use id_base::{DeviceId, IdempotencyKey, InviteId, MasterId};
use serde::{Deserialize, Serialize};

use crate::bootstrap::{Capability, LimitsW};
use crate::secret::{InviteUri, PairingCode};
use crate::types::{
    DeviceKind, Ext, IsSelf, MAX_NAME, Replayed, StaticPub, UnixMillis, WireActor, ext_list, name,
};
use crate::validate::{list, range, text, text_list};

/// Shortest invite lifetime in seconds.
pub const MIN_INVITE_TTL_S: u32 = 60;
/// Longest invite lifetime in seconds.
pub const MAX_INVITE_TTL_S: u32 = 900;
const MAX_ENDPOINTS: usize = 8;
const MAX_ENDPOINT: usize = 256;
const MAX_INVITES: usize = 64;
const MAX_DEVICES: usize = 256;
const MAX_CAPABILITIES: usize = 32;

/// Redeems an invite on an unpaired connection (0x0101).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
    /// The invite.
    pub invite_id: InviteId,
    /// The invite's code.
    pub code: PairingCode,
    /// Name for the new device, 1..64 bytes.
    pub device_name: String,
    /// Device kind.
    pub device_kind: DeviceKind,
}

impl Validate for Pair {
    fn validate(&self) -> Result<(), Error> {
        name("device_name", &self.device_name)
    }
}

/// Pairing succeeded; the connection is upgraded in place (0x0102).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Paired {
    /// The master; the client checks it against the channel peer key.
    pub master_id: MasterId,
    /// The new device.
    pub device_id: DeviceId,
    /// The device name.
    pub device_name: String,
    /// Granted capabilities.
    pub capabilities: Vec<Capability>,
    /// Limits for the upgraded connection.
    pub limits: LimitsW,
}

impl Validate for Paired {
    fn validate(&self) -> Result<(), Error> {
        name("device_name", &self.device_name)?;
        list("capabilities", &self.capabilities, 0, MAX_CAPABILITIES)?;
        self.limits.validate()
    }
}

/// Creates a single-use invite (0x0103).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateInvite {
    /// Label, at most 64 bytes.
    pub label: String,
    /// Lifetime, 60..900 s.
    pub ttl_s: u32,
    /// Idempotency key (master scope).
    pub idempotency_key: IdempotencyKey,
}

impl Validate for CreateInvite {
    fn validate(&self) -> Result<(), Error> {
        text("label", &self.label, 0, MAX_NAME)?;
        range("ttl_s", self.ttl_s, MIN_INVITE_TTL_S, MAX_INVITE_TTL_S)
    }
}

/// The created invite; the only frame that carries its code (0x0104).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InviteCreated {
    /// The invite.
    pub invite_id: InviteId,
    /// The code (redacted in `Debug`).
    pub code: PairingCode,
    /// This master.
    pub master_id: MasterId,
    /// This master's Noise static key, for pinning.
    pub master_static_pub: StaticPub,
    /// Reachable endpoints, at most 8 of 256 bytes.
    pub endpoints: Vec<String>,
    /// Expiry.
    pub expires_at_ms: UnixMillis,
    /// `hn-code://pair?…` (redacted in `Debug`).
    pub uri: InviteUri,
}

impl Validate for InviteCreated {
    fn validate(&self) -> Result<(), Error> {
        text_list("endpoints", &self.endpoints, 0, MAX_ENDPOINTS, MAX_ENDPOINT)?;
        self.uri.validate()
    }
}

/// Lists invites (0x0105).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListInvites {}

/// One invite, without its code.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InviteInfoW {
    /// The invite.
    pub invite_id: InviteId,
    /// Label.
    pub label: String,
    /// Creator.
    pub created_by: WireActor,
    /// Expiry.
    pub expires_at_ms: UnixMillis,
    /// When it was used.
    pub used_at_ms: Option<UnixMillis>,
    /// The device it paired.
    pub used_by: Option<DeviceId>,
    /// Attempts left before invalidation.
    pub attempts_left: u8,
}

impl Validate for InviteInfoW {
    fn validate(&self) -> Result<(), Error> {
        text("label", &self.label, 0, MAX_NAME)
    }
}

/// Invite listing (0x0106).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InviteList {
    /// At most 64 invites.
    pub invites: Vec<InviteInfoW>,
}

impl Validate for InviteList {
    fn validate(&self) -> Result<(), Error> {
        list("invites", &self.invites, 0, MAX_INVITES)
    }
}

/// Revokes an invite; a used or expired invite is a no-op (0x0107).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevokeInvite {
    /// The invite.
    pub invite_id: InviteId,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
}

/// Answer to `RevokeInvite` (0x0108).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InviteRevoked {
    /// The invite.
    pub invite_id: InviteId,
    /// Replay marker.
    pub replayed: Replayed,
}

/// Lists devices (0x0109).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListDevices {}

/// One paired device.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceInfo {
    /// Fingerprint.
    pub device_id: DeviceId,
    /// Name.
    pub name: String,
    /// Kind.
    pub kind: DeviceKind,
    /// Pairing time.
    pub paired_at_ms: UnixMillis,
    /// The invite used.
    pub paired_via: Option<InviteId>,
    /// Last connection time.
    pub last_seen_ms: UnixMillis,
    /// Revocation time.
    pub revoked_at_ms: Option<UnixMillis>,
    /// Who revoked it.
    pub revoked_by: Option<WireActor>,
    /// Whether this row is the caller.
    pub this_connection: IsSelf,
    /// Extensions.
    pub ext: Vec<Ext>,
}

impl Validate for DeviceInfo {
    fn validate(&self) -> Result<(), Error> {
        name("name", &self.name)?;
        ext_list(&self.ext)
    }
}

/// Device listing (0x010A).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceList {
    /// At most 256 devices.
    pub devices: Vec<DeviceInfo>,
}

impl Validate for DeviceList {
    fn validate(&self) -> Result<(), Error> {
        list("devices", &self.devices, 0, MAX_DEVICES)
    }
}

/// Renames a device (0x010B).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameDevice {
    /// The device.
    pub device_id: DeviceId,
    /// New name, 1..64 bytes.
    pub name: String,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
}

impl Validate for RenameDevice {
    fn validate(&self) -> Result<(), Error> {
        name("name", &self.name)
    }
}

/// Answer to `RenameDevice` and `RevokeDevice` (0x010C).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceUpdated {
    /// The device after the change.
    pub device: DeviceInfo,
    /// Replay marker.
    pub replayed: Replayed,
}

impl Validate for DeviceUpdated {
    fn validate(&self) -> Result<(), Error> {
        self.device.validate()
    }
}

/// Revokes a device; its live connections get `Goodbye{revoked}` (0x010D).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevokeDevice {
    /// The device.
    pub device_id: DeviceId,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
}

no_bounds!(
    ListInvites,
    RevokeInvite,
    InviteRevoked,
    ListDevices,
    RevokeDevice
);

wire_body! {
    Pair => PAIR,
    Paired => PAIRED,
    CreateInvite => CREATE_INVITE,
    InviteCreated => INVITE_CREATED,
    ListInvites => LIST_INVITES,
    InviteList => INVITE_LIST,
    RevokeInvite => REVOKE_INVITE,
    InviteRevoked => INVITE_REVOKED,
    ListDevices => LIST_DEVICES,
    DeviceList => DEVICE_LIST,
    RenameDevice => RENAME_DEVICE,
    DeviceUpdated => DEVICE_UPDATED,
    RevokeDevice => REVOKE_DEVICE,
}
