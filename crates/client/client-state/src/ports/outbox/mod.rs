//! The durable outbox port, shared by the runtimes of one device (S3-3 §9.3).
use crate::prelude::*;

use std::fmt;
use std::time::Duration;

use id_base::{IdempotencyKey, MasterId, SessionId};
use time_base::Timestamp;

use crate::view::OutboxState;

/// Byte bound of one stored intent payload.
pub const MAX_OUTBOX_PAYLOAD_BYTES: usize = 64 * 1024;

/// How often an owner refreshes its heartbeat.
pub const OUTBOX_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(15);

/// Heartbeat age after which another runtime may take an owner's entries over.
pub const OUTBOX_OWNER_STALE_AFTER: Duration = Duration::from_secs(60);

/// One runtime instance owning outbox entries; random per process start.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct OwnerInstance([u8; 16]);

impl OwnerInstance {
    /// Wraps instance bytes.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// The instance bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl From<[u8; 16]> for OwnerInstance {
    fn from(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }
}

impl fmt::Debug for OwnerInstance {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, ..] = self.0;
        write!(formatter, "OwnerInstance({a:02x}{b:02x}{c:02x}{d:02x})")
    }
}

/// One persisted outbox entry. The payload never carries a secret.
#[derive(Clone, Eq, PartialEq)]
pub struct StoredIntent {
    /// The master it is sent to.
    pub master: MasterId,
    /// The key every send carries; identifies the entry.
    pub idempotency_key: IdempotencyKey,
    /// The session whose order it keeps.
    pub session: Option<SessionId>,
    /// State; the caller resends a loaded `Sent` entry as `Uncertain`.
    pub state: OutboxState,
    /// Sends so far.
    pub attempts: u32,
    /// When the intent was queued.
    pub created_at: Timestamp,
    /// The encoded intent, at most [`MAX_OUTBOX_PAYLOAD_BYTES`].
    pub payload: Vec<u8>,
}

impl fmt::Debug for StoredIntent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoredIntent")
            .field("master", &self.master)
            .field("idempotency_key", &self.idempotency_key)
            .field("session", &self.session)
            .field("state", &self.state)
            .field("attempts", &self.attempts)
            .field("created_at", &self.created_at)
            .field("len", &self.payload.len())
            .finish()
    }
}

/// Persists outbox entries with an owner and heartbeat. Open trait, object-safe.
///
/// Only the owner replays an entry. Entries whose owner heartbeat is older than
/// [`OUTBOX_OWNER_STALE_AFTER`] pass to the next claimer. Methods block on I/O;
/// the runtime calls them on its blocking pool and owns the deadline.
pub trait OutboxStore: Send + Sync {
    /// Inserts the entry for `owner`, or updates it when `owner` holds it.
    /// New entries order after every stored entry of the master.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::PortConflict`] when another instance owns the entry or the
    /// master is unknown or revoked, [`ErrorKind::Invalid`] for a value out of
    /// bounds, [`ErrorKind::Port`] when the store fails. Nothing changes on error.
    fn put_intent(
        &self,
        owner: OwnerInstance,
        intent: &StoredIntent,
        now: Timestamp,
    ) -> Result<(), Error>;

    /// Deletes a finished entry `owner` holds. Absent entries are not an error.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::PortConflict`] when another instance owns it, [`ErrorKind::Port`]
    /// when the store fails. Nothing changes on error.
    fn remove_intent(
        &self,
        owner: OwnerInstance,
        master: MasterId,
        key: IdempotencyKey,
    ) -> Result<(), Error>;

    /// Refreshes the heartbeat of every entry `owner` holds.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the store fails; heartbeats stay as they were.
    fn heartbeat(&self, owner: OwnerInstance, now: Timestamp) -> Result<(), Error>;

    /// Takes over the master's entries whose owner is stale, then returns every
    /// entry `owner` holds for it, in intent order.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the store fails; nothing changes.
    fn claim_intents(
        &self,
        owner: OwnerInstance,
        master: MasterId,
        now: Timestamp,
    ) -> Result<Vec<StoredIntent>, Error>;
}
