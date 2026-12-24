//! Model servers and what one takes at the same time (0x0311, 0x0312).
use crate::prelude::*;

use id_base::ServerAddress;
use serde::{Deserialize, Serialize};

use crate::types::QueueOrderCode;

/// What a model server takes and who goes next.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelServerSettingsW {
    /// Requests at once, at least 1; `None` sets no limit.
    pub requests_at_once: Option<u16>,
    /// Order of the queue.
    pub order: QueueOrderCode,
    /// Seconds a started request may take to its first token.
    pub first_token_secs: u32,
}

/// A model server that profiles use.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelServerW {
    /// Its address.
    pub address: ServerAddress,
    /// Its settings.
    pub settings: ModelServerSettingsW,
}

/// Replaces the settings of a server as a whole (0x0311). Idempotent by nature.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetModelServer {
    /// The server with its new settings.
    pub server: ModelServerW,
}

/// The server after the change (0x0312).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelServerInfo {
    /// The server with the settings in force.
    pub server: ModelServerW,
}

no_bounds!(ModelServerW, SetModelServer, ModelServerInfo);

wire_body! {
    SetModelServer => SET_MODEL_SERVER,
    ModelServerInfo => MODEL_SERVER_INFO,
}
