use crate::prelude::*;

use crate::types::{MAX_BLOB_CHUNK_POSTCARD, WireBytes, WireDigest};
use crate::validate::{BoundReason, bound, range};
use id_base::{ApprovalId, SessionId, ToolCallId};
use serde::{Deserialize, Serialize};

/// Whose arguments a read names.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ToolArgsOf {
    Approval(ApprovalId),
    Call(ToolCallId),
}

/// Reads exact committed tool arguments, verified in full before range delivery.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadToolArgs {
    pub session_id: SessionId,
    pub of: ToolArgsOf,
    pub offset: u64,
    pub len: u32,
}

impl Validate for ReadToolArgs {
    fn validate(&self) -> Result<(), Error> {
        range("len", self.len as usize, 1, MAX_BLOB_CHUNK_POSTCARD)?;
        if self.offset.checked_add(u64::from(self.len)).is_none() {
            return Err(bound("offset", BoundReason::OutOfRange));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolArgs {
    pub of: ToolArgsOf,
    pub digest: WireDigest,
    pub offset: u64,
    pub total_size: u64,
    pub data: WireBytes,
}

impl Validate for ToolArgs {
    fn validate(&self) -> Result<(), Error> {
        range("data", self.data.len(), 0, MAX_BLOB_CHUNK_POSTCARD)?;
        if self
            .offset
            .checked_add(self.data.len() as u64)
            .is_none_or(|end| end > self.total_size)
        {
            return Err(bound("offset", BoundReason::OutOfRange));
        }
        Ok(())
    }
}
