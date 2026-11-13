//! Stored records to `WireEvent` (S3-2 §4.1): a byte copy, no body decode.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use protocol::{WireBytes, WireEvent, WireEventHash};
use session_runtime::re_exports::EncodedRecord;

pub(crate) fn wire_event(record: &EncodedRecord) -> WireEvent {
    WireEvent {
        seq: record.record().seq().get(),
        hash: WireEventHash::from_bytes(record.hash().into_bytes()),
        record: WireBytes::new(record.as_bytes().to_vec()),
    }
}
