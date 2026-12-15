//! Per-master connection views and the master registry entry.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{fmt, time::Instant};

use id_base::{DeviceId, InviteId, MasterId};
use protocol::PairingCode;

use super::codes::DeviceKind;

/// A master to hold a connection to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MasterSpec {
    /// Pinned identity, derived from the master's static key.
    pub id: MasterId,
    /// Display label.
    pub label: String,
    /// Endpoints to try, passed through to the runtime.
    pub endpoints: Vec<String>,
    /// Connect as soon as the master is added.
    pub auto_connect: bool,
    /// Invite to redeem if the master answers unpaired.
    pub ticket: Option<PairingTicket>,
    /// The registry's standing; a revoked master starts in [`MasterPhase::Revoked`].
    pub state: crate::ports::MasterState,
}

/// An invite the UI collected. Debug redacts the code.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PairingTicket {
    /// The invite.
    pub invite_id: InviteId,
    /// The single-use code.
    pub code: PairingSecret,
    /// Name for this device, 1..64 bytes.
    pub device_name: String,
    /// Kind of this device.
    pub device_kind: DeviceKind,
}

/// A 128-bit pairing code. There is no accessor UIs could log by accident.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct PairingSecret(PairingCode);

impl PairingSecret {
    /// Wraps code bytes taken from an invite.
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(PairingCode::from_bytes(bytes))
    }

    pub(crate) const fn code(self) -> PairingCode {
        self.0
    }
}

impl fmt::Debug for PairingSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PairingSecret(<redacted>)")
    }
}

/// Where one master's connection stands (S3-1 §3.2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MasterPhase {
    /// Not connected, and no retry scheduled.
    Disconnected,
    /// The runtime is opening the transport.
    Connecting,
    /// The transport is up; the secure channel is being established.
    Handshaking,
    /// `Hello` sent, waiting for `Welcome`.
    Negotiating,
    /// The master does not know this device and no invite is at hand.
    PairingRequired,
    /// `Pair` sent, waiting for `Paired`.
    Pairing,
    /// Connected and usable.
    Ready,
    /// Waiting to reconnect.
    Backoff {
        /// When the next attempt starts.
        until: Instant,
    },
    /// This device was revoked; terminal until the user acts.
    Revoked,
    /// No common protocol version; terminal until the client is upgraded.
    VersionMismatch {
        /// Lowest version the master supports, if it said.
        min: Option<u16>,
        /// Highest version the master supports, if it said.
        max: Option<u16>,
    },
    /// The peer is not the pinned master; terminal.
    WrongMaster,
}

/// Which side of a protocol mismatch is older.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VersionSkew {
    /// The master speaks a newer protocol: update the app.
    AppOlder,
    /// The master speaks an older protocol: update or restart the master.
    MasterOlder,
    /// The master gave no usable range.
    Unknown,
}

impl MasterPhase {
    /// Which side is older in a version mismatch; `None` in any other phase.
    pub fn version_skew(self) -> Option<VersionSkew> {
        let Self::VersionMismatch { min, max } = self else {
            return None;
        };
        Some(match (min, max) {
            (Some(min), _) if min > protocol::PROTOCOL_VERSION => VersionSkew::AppOlder,
            (_, Some(max)) if max < protocol::PROTOCOL_VERSION => VersionSkew::MasterOlder,
            _ => VersionSkew::Unknown,
        })
    }

    /// Whether only a user action can leave this phase.
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Revoked | Self::VersionMismatch { .. } | Self::WrongMaster
        )
    }
}

/// This device as a master knows it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceView {
    /// Device fingerprint.
    pub id: DeviceId,
    /// Device name.
    pub name: String,
}

/// One master's connection state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConnectionView {
    /// The master.
    pub master: MasterId,
    /// Local label.
    pub label: String,
    /// The name the master gave itself, once known.
    pub master_name: Option<String>,
    /// Connection phase.
    pub phase: MasterPhase,
    /// This device, once paired.
    pub device: Option<DeviceView>,
    /// Capabilities the master granted on the current connection.
    pub capabilities: Vec<String>,
    /// Largest blob chunk the current connection allows, the `chunk_len` for
    /// [`super::BlobText::new`]; `None` until negotiated.
    pub max_blob_chunk: Option<u32>,
}
