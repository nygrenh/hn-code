//! Paired devices (S3-1 §2.14, §7.4).
use crate::prelude::*;

use std::time::Duration;

use id_base::{InviteId, STATIC_PUB_LEN};

use crate::Precondition;

/// `devices.last_seen_at` is written at most this often per device.
pub const LAST_SEEN_WRITE_INTERVAL: Duration = Duration::from_secs(5 * 60);

text_newtype!(
    /// A device's display name.
    DeviceName,
    "device_name",
    1,
    64
);

/// A device's Noise static public key. Public, but `Debug` keeps logs short.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub struct DeviceStaticPub([u8; STATIC_PUB_LEN]);

/// The kind of client a device runs.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeviceKind {
    /// The `hn-code` command line.
    Cli,
    /// The desktop GUI.
    Gui,
    /// A mobile client.
    Mobile,
    /// Anything else.
    Other,
}

/// Where a revoke request came from.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RevokeOrigin {
    /// A control RPC from a paired device.
    Remote,
    /// The local master CLI, which may revoke the last device.
    LocalCli,
}

/// When and by whom a device was revoked.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Revocation {
    /// When it was revoked.
    pub at: Timestamp,
    /// Who revoked it.
    pub by: Actor,
}

/// A device about to be paired; its id is derived from the key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewDevice {
    /// The device's Noise static public key.
    pub static_pub: DeviceStaticPub,
    /// Display name.
    pub name: DeviceName,
    /// Client kind.
    pub kind: DeviceKind,
}

/// The fields of a [`Device`], validated together on construction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceParts {
    /// Fingerprint of `static_pub`.
    pub device_id: DeviceId,
    /// Noise static public key.
    pub static_pub: DeviceStaticPub,
    /// Display name.
    pub name: DeviceName,
    /// Client kind.
    pub kind: DeviceKind,
    /// When it was paired.
    pub paired_at: Timestamp,
    /// The invite that paired it.
    pub paired_via_invite: Option<InviteId>,
    /// Last time it was seen, throttled.
    pub last_seen_at: Option<Timestamp>,
    /// Set once revoked; rows stay for audit.
    pub revocation: Option<Revocation>,
    /// Feed position of the last change.
    pub change_seq: ChangeSeq,
}

/// A device record whose id is proven to match its key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Device {
    parts: DeviceParts,
}

impl DeviceStaticPub {
    /// Wraps key bytes.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; STATIC_PUB_LEN]) -> Self {
        Self(bytes)
    }

    /// Returns the key bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; STATIC_PUB_LEN] {
        &self.0
    }

    /// Derives the device id.
    #[must_use]
    pub fn device_id(&self) -> DeviceId {
        DeviceId::from_static_pub(&self.0)
    }
}

impl std::fmt::Debug for DeviceStaticPub {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "DeviceStaticPub(of {})",
            self.device_id().to_short_string()
        )
    }
}

impl Device {
    /// Validates a record by recomputing the fingerprint, as every read must.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Corrupt`] when `device_id` is not the fingerprint of
    /// `static_pub`.
    pub fn from_parts(parts: DeviceParts) -> Result<Self, Error> {
        if parts.static_pub.device_id() != parts.device_id {
            return Err(catalog_err!(
                Corrupt {
                    entity: CatalogEntity::Device,
                    detail: "device id does not match the static key fingerprint"
                },
                "device id does not match the static key fingerprint"
            ));
        }
        Ok(Self { parts })
    }

    /// Returns the validated fields.
    #[must_use]
    pub const fn parts(&self) -> &DeviceParts {
        &self.parts
    }

    /// Returns the validated fields by value.
    #[must_use]
    pub fn into_parts(self) -> DeviceParts {
        self.parts
    }

    /// Returns whether the device was revoked.
    #[must_use]
    pub const fn is_revoked(&self) -> bool {
        self.parts.revocation.is_some()
    }

    /// Checks that a connection with this key may be authorized.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::DeviceRevoked`] for a revoked key.
    pub fn ensure_authorized(&self) -> Result<(), Error> {
        if self.is_revoked() {
            return Err(catalog_err!(DeviceRevoked, "device is revoked"));
        }
        Ok(())
    }

    /// The lock-out rule: remotely revoking the last active device is refused.
    /// Revoking a device that is already revoked is a no-op and always allowed.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::PreconditionFailed`] with [`Precondition::LastDevice`].
    pub fn ensure_revocable(&self, active_devices: u32, origin: RevokeOrigin) -> Result<(), Error> {
        if !self.is_revoked() && active_devices <= 1 && origin == RevokeOrigin::Remote {
            return Err(catalog_err!(
                PreconditionFailed {
                    reason: Precondition::LastDevice
                },
                "the last device can only be revoked locally"
            ));
        }
        Ok(())
    }

    /// Returns whether `last_seen_at` is due a write at `now`.
    #[must_use]
    pub fn last_seen_due(&self, now: Timestamp) -> bool {
        self.parts.last_seen_at.is_none_or(|last_seen| {
            now.saturating_duration_since(last_seen) >= LAST_SEEN_WRITE_INTERVAL
        })
    }
}
