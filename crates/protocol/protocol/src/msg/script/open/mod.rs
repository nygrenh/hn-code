use crate::prelude::*;

use super::{MAX_SCRIPT_PAGE_BYTES, ScriptCallW, ToolOriginW};
use crate::types::WireEventHash;
use crate::validate::{BoundReason, bound, list, range};
use id_base::SessionId;
use serde::{Deserialize, Serialize};

/// Reads the running script of a session and its open children.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadOpenScript {
    pub session_id: SessionId,
    /// Bounds the child rows; the script's own row comes on top.
    pub byte_limit: u32,
}

impl Validate for ReadOpenScript {
    fn validate(&self) -> Result<(), Error> {
        range("byte_limit", self.byte_limit, 1, MAX_SCRIPT_PAGE_BYTES)
    }
}

/// The running script; at most one runs at a time.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenScriptPage {
    pub open: Option<Box<OpenScriptW>>,
}

/// A running script and its open children at one head.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenScriptW {
    pub head_seq: u64,
    pub head_hash: WireEventHash,
    pub script: ScriptCallW,
    /// Every open child, listed or not.
    pub total: u32,
    /// The first of them by ordinal.
    pub rows: Vec<ScriptCallW>,
}

impl Validate for OpenScriptPage {
    fn validate(&self) -> Result<(), Error> {
        let Some(open) = self.open.as_deref() else {
            return Ok(());
        };
        let malformed = || bound("page", BoundReason::Malformed);
        list("rows", &open.rows, 0, open.total as usize)?;
        let script = &open.script;
        script.validate()?;
        if !matches!(script.origin, ToolOriginW::Model { .. })
            || script.tool != "run_script"
            || !script.started
            || script.status.is_some()
            || script.requested_seq > open.head_seq
        {
            return Err(malformed());
        }
        let mut previous = None;
        for row in &open.rows {
            let ToolOriginW::Script {
                parent, ordinal, ..
            } = row.origin
            else {
                return Err(malformed());
            };
            if parent != script.call_id
                || row.turn_id != script.turn_id
                || row.status.is_some()
                || row.requested_seq <= script.requested_seq
                || row.requested_seq > open.head_seq
                || previous.is_some_and(|previous| ordinal <= previous)
            {
                return Err(malformed());
            }
            previous = Some(ordinal);
        }
        Ok(())
    }
}
