//! The session index: lifecycle, availability, status and the summary mirror.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

pub use entry::{
    IndexUpdate, IndexUpdateDrop, IndexUpdateOutcome, SessionIndexEntry, SessionIndexParts,
    SessionSummary,
};
pub use lifecycle::{Archival, DeleteRequest, SessionActivity, SessionLifecycle};
pub use status::{
    AvailabilityReason, QueuedCount, SessionAvailability, SessionErrorReason, SessionMode,
    SessionStatus, SessionTitle, TitleSource,
};

mod entry;
mod lifecycle;
mod status;
