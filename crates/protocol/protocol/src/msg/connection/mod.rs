//! Connection kinds (0x00xx, S3-2 §3.1).
use crate::prelude::*;

use id_base::MasterId;
use serde::{Deserialize, Serialize};

use crate::header::Corr;
use crate::types::{Ext, GoodbyeReason, MAX_NAME, Mode, ToolEffect, UnixMillis, ext_list};
use crate::validate::{count, list, text};

const MAX_GOODBYE_MESSAGE: usize = 256;
const MAX_PROVIDER_KINDS: usize = 32;
const MAX_MODES: usize = 16;
const MAX_TOOLS: usize = 128;
const MAX_TOOL_EFFECTS: usize = 8;
const MAX_TOOL_DESCRIPTION: usize = 512;

/// Liveness probe (0x0004); exempt from the in-flight cap.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ping {
    /// Echoed in `Pong`.
    pub nonce: u64,
}

/// Answer to `Ping` (0x0005).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pong {
    /// The `Ping` nonce.
    pub nonce: u64,
    /// Server clock.
    pub server_time_ms: UnixMillis,
}

/// Either peer closes after flushing (0x0006).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Goodbye {
    /// Reason code.
    pub reason: GoodbyeReason,
    /// Safe message, at most 256 bytes.
    pub message: String,
    /// Retry hint.
    pub retry_after_ms: Option<u32>,
}

impl Validate for Goodbye {
    fn validate(&self) -> Result<(), Error> {
        text("message", &self.message, 0, MAX_GOODBYE_MESSAGE)
    }
}

/// Best-effort cancellation of an in-flight request (0x0007).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelRequest {
    /// The request's `corr`.
    pub target: Corr,
}

/// Reads master capabilities (0x0008).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetMasterInfo {}

/// A provider kind the master supports.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderKindW {
    /// Kind key, at most 32 bytes.
    pub kind: String,
    /// Display label, at most 64 bytes.
    pub label: String,
}

impl Validate for ProviderKindW {
    fn validate(&self) -> Result<(), Error> {
        text("provider_kinds.kind", &self.kind, 1, 32)?;
        text("provider_kinds.label", &self.label, 0, MAX_NAME)
    }
}

/// A tool the master's runtime offers.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolInfoW {
    /// Tool name, at most 64 bytes.
    pub name: String,
    /// Declared effects, at most 8.
    pub effects: Vec<ToolEffect>,
    /// Description, at most 512 bytes.
    pub description: String,
}

impl Validate for ToolInfoW {
    fn validate(&self) -> Result<(), Error> {
        text("tools.name", &self.name, 1, MAX_NAME)?;
        count("tools.effects", self.effects.len(), 0, MAX_TOOL_EFFECTS)?;
        text(
            "tools.description",
            &self.description,
            0,
            MAX_TOOL_DESCRIPTION,
        )
    }
}

/// Supervisor caps (D10).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MasterCaps {
    /// Most concurrently executing sessions.
    pub max_executing_sessions: u16,
    /// Most concurrent processes.
    pub max_processes: u16,
}

/// Runtime-provided master description (0x0009).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MasterInfo {
    /// This master.
    pub master_id: MasterId,
    /// Display name, at most 64 bytes.
    pub name: String,
    /// Provider kinds, at most 32.
    pub provider_kinds: Vec<ProviderKindW>,
    /// Supported modes, at most 16.
    pub modes: Vec<Mode>,
    /// Offered tools, at most 128.
    pub tools: Vec<ToolInfoW>,
    /// Supervisor caps.
    pub caps: MasterCaps,
    /// Extensions.
    pub ext: Vec<Ext>,
}

impl Validate for MasterInfo {
    fn validate(&self) -> Result<(), Error> {
        text("name", &self.name, 0, MAX_NAME)?;
        list(
            "provider_kinds",
            &self.provider_kinds,
            0,
            MAX_PROVIDER_KINDS,
        )?;
        count("modes", self.modes.len(), 0, MAX_MODES)?;
        list("tools", &self.tools, 0, MAX_TOOLS)?;
        ext_list(&self.ext)
    }
}

no_bounds!(Ping, Pong, CancelRequest, GetMasterInfo, MasterCaps);

wire_body! {
    Ping => PING,
    Pong => PONG,
    Goodbye => GOODBYE,
    CancelRequest => CANCEL_REQUEST,
    GetMasterInfo => GET_MASTER_INFO,
    MasterInfo => MASTER_INFO,
}
