//! Bootstrap kinds `Hello`, `Welcome`, `Reject` (S3-2 §2). Always JSON:
//! additive only, unknown fields ignored, absent `Option` fields read as `None`.
use crate::prelude::*;

use id_base::{DeviceId, MasterId};
use serde::{Deserialize, Serialize};

use crate::types::{MAX_NAME, UnixMillis, name};
use crate::validate::{BoundReason, bound, list, text};

pub use limits::LimitsW;
pub use reject::{Reject, RejectCode, RejectReason};

mod limits;
mod reject;

/// Largest encoded `Hello` body.
pub const MAX_HELLO: usize = 4_096;
/// Largest encoded `Welcome` or `Reject` body.
pub const MAX_WELCOME: usize = 8_192;
/// Smallest grantable idle timeout.
pub const MIN_IDLE_MS: u32 = 30_000;
/// Largest grantable idle timeout.
pub const MAX_IDLE_MS: u32 = 300_000;
/// Idle timeout when the client has no preference.
pub const DEFAULT_IDLE_MS: u32 = 45_000;
const MAX_CAPABILITIES: usize = 32;
pub(crate) const MAX_CAPABILITY: usize = 32;
pub(crate) const MAX_CODECS: usize = 4;
const MAX_CODEC_NAME: usize = 16;

/// Reserved extension object; unknown members are ignored.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct BootstrapExt {}

/// An inclusive protocol version range.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProtocolRange {
    /// Lowest supported version.
    pub min: u16,
    /// Highest supported version.
    pub max: u16,
}

impl ProtocolRange {
    /// The only range v10 speaks: `{10, 10}`.
    pub const V10: Self = Self {
        min: crate::PROTOCOL_VERSION,
        max: crate::PROTOCOL_VERSION,
    };
}

/// A capability name, at most 32 bytes.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Capability(String);

impl Capability {
    /// Unpaired connection may pair.
    pub const PAIR: &str = "pair";
    /// Catalog, device and profile control.
    pub const CONTROL: &str = "control";
    /// Work items and queue.
    pub const WORK: &str = "work";
    /// Blob reads and uploads.
    pub const BLOBS: &str = "blobs";
    /// Block deltas.
    pub const DELTAS: &str = "deltas";
    /// Tool-argument deltas.
    pub const TOOL_ARGS_DELTAS: &str = "tool_args_deltas";
    /// Workspace reads (gate G6).
    pub const WORKSPACE_READS: &str = "workspace_reads";
    /// Extension tails, version 1.
    pub const EXT_V1: &str = "ext_v1";
    /// Reserved: federation.
    pub const FEDERATION: &str = "federation";

    /// Wraps a name.
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    /// Borrows the capability name.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether this is `name`.
    pub fn is(&self, name: &str) -> bool {
        self.0 == name
    }
}

impl Validate for Capability {
    fn validate(&self) -> Result<(), Error> {
        text("capability", &self.0, 1, MAX_CAPABILITY)
    }
}

/// A codec name as offered by a client; unknown names are kept.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CodecName(String);

impl CodecName {
    /// Wraps a codec name.
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    /// Borrows the codec name.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The codec this name selects, if known.
    pub fn codec(&self) -> Option<WireCodec> {
        match self.0.as_str() {
            "postcard" => Some(WireCodec::Postcard),
            "json" => Some(WireCodec::Json),
            _ => None,
        }
    }
}

impl From<WireCodec> for CodecName {
    fn from(codec: WireCodec) -> Self {
        Self::new(codec.as_str())
    }
}

impl Validate for CodecName {
    fn validate(&self) -> Result<(), Error> {
        text("codecs", &self.0, 1, MAX_CODEC_NAME)
    }
}

/// A negotiable body codec. Variant order is append-only.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum WireCodec {
    /// Postcard (primary).
    Postcard,
    /// JSON (diagnostic).
    Json,
}

impl WireCodec {
    /// The name used in `Hello.codecs`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Postcard => "postcard",
            Self::Json => "json",
        }
    }
}

/// Client self-description; diagnostics only, not trusted.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ClientInfo {
    /// Client kind, at most 16 bytes.
    pub kind: String,
    /// Client name, at most 64 bytes.
    pub name: String,
    /// Build string, at most 64 bytes.
    pub build: String,
}

impl Validate for ClientInfo {
    fn validate(&self) -> Result<(), Error> {
        text("client.kind", &self.kind, 0, 16)?;
        text("client.name", &self.name, 0, MAX_NAME)?;
        text("client.build", &self.build, 0, MAX_NAME)
    }
}

/// C→S first frame (0x0001).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    /// Supported versions; v10 clients send `{10, 10}`.
    pub protocol: ProtocolRange,
    /// Codecs in preference order, 1-4 entries.
    pub codecs: Vec<CodecName>,
    /// The master the client intends to reach.
    pub master_id: MasterId,
    /// Client description.
    pub client: ClientInfo,
    /// Client features, at most 32.
    pub capabilities: Vec<Capability>,
    /// Requested idle timeout; clamped by [`Hello::granted_idle_ms`].
    pub idle_ms: u32,
    /// Reserved extension object.
    pub ext: BootstrapExt,
}

impl Hello {
    /// The idle timeout the server grants: `idle_ms` clamped to 30-300 s.
    pub fn granted_idle_ms(&self) -> u32 {
        self.idle_ms.clamp(MIN_IDLE_MS, MAX_IDLE_MS)
    }
}

impl Validate for Hello {
    fn validate(&self) -> Result<(), Error> {
        if self.protocol.min > self.protocol.max {
            return Err(bound("protocol", BoundReason::OutOfRange));
        }
        list("codecs", &self.codecs, 1, MAX_CODECS)?;
        self.client.validate()?;
        list("capabilities", &self.capabilities, 0, MAX_CAPABILITIES)
    }
}

/// The master as named in `Welcome`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WelcomeMaster {
    /// Must equal `MasterId(pinned key)` (D9.9).
    pub id: MasterId,
    /// Display name.
    pub name: String,
}

/// The device as named in `Welcome`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WelcomeDevice {
    /// Device fingerprint.
    pub id: DeviceId,
    /// Device name.
    pub name: String,
}

/// S→C acceptance (0x0002).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Welcome {
    /// Chosen version.
    pub protocol: u16,
    /// Chosen codec for every later frame.
    pub codec: CodecName,
    /// This master.
    pub master: WelcomeMaster,
    /// The paired device; `None` on an unpaired connection.
    pub device: Option<WelcomeDevice>,
    /// Granted capabilities.
    pub capabilities: Vec<Capability>,
    /// Connection limits.
    pub limits: LimitsW,
    /// Server clock, for skew display only.
    pub server_time_ms: UnixMillis,
    /// Reserved extension object.
    pub ext: BootstrapExt,
}

impl Validate for Welcome {
    fn validate(&self) -> Result<(), Error> {
        self.codec.validate()?;
        text("master.name", &self.master.name, 0, MAX_NAME)?;
        if let Some(device) = &self.device {
            name("device.name", &device.name)?;
        }
        list("capabilities", &self.capabilities, 0, MAX_CAPABILITIES)?;
        self.limits.validate()
    }
}
