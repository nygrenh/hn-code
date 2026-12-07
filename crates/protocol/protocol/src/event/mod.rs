//! The durable event envelope on the wire (S3-2 §4.1, S4 R-01).
use crate::prelude::*;

use serde::{Deserialize, Serialize};

use crate::types::{WireBytes, WireEventHash};
use crate::validate::{BoundReason, bound};

/// Largest stored event record (`MAX_EVENT_BYTES`).
pub const MAX_EVENT_BYTES: usize = 32_768;

/// One committed event: the stored record bytes plus redundant cursor copies.
///
/// `record` is opaque here; clients decode it with `hn-code-event-records`,
/// recompute `hash` and check both copies against it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireEvent {
    /// 1-based commit order (copy of `record.seq`).
    pub seq: u64,
    /// Copy of `SHA-256(b"hn-code:event:v1\0" ‖ record)`.
    pub hash: WireEventHash,
    /// The stored `events.record` bytes, exactly as hashed.
    pub record: WireBytes,
}

impl Validate for WireEvent {
    fn validate(&self) -> Result<(), Error> {
        if self.seq == 0 {
            return Err(bound("seq", BoundReason::OutOfRange));
        }
        if self.record.is_empty() {
            return Err(bound("record", BoundReason::TooShort));
        }
        if self.record.len() > MAX_EVENT_BYTES {
            return Err(bound("record", BoundReason::TooLong));
        }
        Ok(())
    }
}
