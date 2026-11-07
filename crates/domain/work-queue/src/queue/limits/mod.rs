//! Per-session queue bounds.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

/// Default bound on queued items per session.
const DEFAULT_MAX_QUEUED_ITEMS: u32 = 256;
/// Default bound on the stored payload bytes of queued items per session.
const DEFAULT_MAX_QUEUED_BYTES: u64 = 8 * 1024 * 1024;

text_enum!(
    /// Which queue bound an enqueue exceeded.
    QueueLimitKind, "queue_limit" {
        /// Queued item count.
        Items = "queue_items",
        /// Queued payload bytes.
        Bytes = "queue_bytes",
    }
);

/// Per-session queue bounds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueueLimits {
    /// Most queued items.
    pub max_items: u32,
    /// Most stored payload bytes across queued items.
    pub max_bytes: u64,
}

impl Default for QueueLimits {
    fn default() -> Self {
        Self {
            max_items: DEFAULT_MAX_QUEUED_ITEMS,
            max_bytes: DEFAULT_MAX_QUEUED_BYTES,
        }
    }
}
