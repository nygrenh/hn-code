//! What the state machine asks the device store to do (S3-3 §9).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use id_base::{IdempotencyKey, MasterId};

use crate::ports::{CacheWrite, StoredIntent};
use crate::view::IntentId;

/// One device-store write, performed off the state owner in effect order.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum StoreWrite {
    /// A cache write; only with [`crate::CacheMode::On`].
    Cache(CacheWrite),
    /// Stores or updates an outbox entry; only with [`crate::OutboxDurability::Durable`].
    PutIntent {
        /// The local intent whose outbox row is being written.
        intent: IntentId,
        /// The stored representation.
        stored: StoredIntent,
    },
    /// Deletes a finished outbox entry.
    RemoveIntent {
        /// The master.
        master: MasterId,
        /// The entry's key.
        key: IdempotencyKey,
    },
    /// A connection reached Ready.
    MasterReady {
        /// The master.
        master: MasterId,
    },
    /// The master refused this device as revoked: mark it revoked and purge its
    /// cached data and outbox.
    MasterRevoked {
        /// The master.
        master: MasterId,
    },
}

/// A stored outbox entry handed back to the state machine, with the intent id
/// its status events carry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClaimedIntent {
    /// The id the runtime allocated for it.
    pub intent: IntentId,
    /// The stored entry.
    pub stored: StoredIntent,
}
