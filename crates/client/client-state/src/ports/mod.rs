//! Ports the runtime implements. Traits only: adapters live outside this crate.
//!
//! [`CredentialStore`], [`ClientCache`], [`ClientRegistry`] and [`OutboxStore`]
//! block on I/O: the runtime runs them on its blocking pool and owns deadlines.
use crate::prelude::*;

use std::fmt;

use event_records::EventHash;
use id_base::{IdempotencyKey, MasterId, SessionId};
use time_base::Timestamp;

pub use cache::{CachedCursor, CatalogKey, CatalogRow, CursorScope, MAX_CATALOG_ROW_BYTES};
pub use outbox::{
    MAX_OUTBOX_PAYLOAD_BYTES, OUTBOX_HEARTBEAT_INTERVAL, OUTBOX_OWNER_STALE_AFTER, OutboxStore,
    OwnerInstance, StoredIntent,
};
pub use registry::{ClientRegistry, MasterState, RegistryRecord};

mod cache;
mod outbox;
mod registry;

/// Secure randomness for idempotency keys and reconnect jitter.
pub trait Entropy: Send {
    /// A fresh UUIDv4 key.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Entropy`] when secure randomness is unavailable;
    /// the intent then fails and nothing is queued.
    fn idempotency_key(&mut self) -> Result<IdempotencyKey, Error>;
}

/// [`Entropy`] from the operating system.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct OsEntropy;

impl Entropy for OsEntropy {
    fn idempotency_key(&mut self) -> Result<IdempotencyKey, Error> {
        IdempotencyKey::random()
            .map_err(|error| client_state_err!(Entropy, "secure randomness is unavailable", error))
    }
}

/// Wall-clock time for stored outbox entries and live progress observations.
pub trait Clock: Send {
    /// The current time.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Port`] when the clock is unreadable; the entry then
    /// stays in memory only or the progress view keeps its previous observation time.
    fn now(&mut self) -> Result<Timestamp, Error>;
}

/// [`Clock`] of the operating system.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&mut self) -> Result<Timestamp, Error> {
        Timestamp::now().map_err(|error| Error::port("clock", error))
    }
}

/// A per-master device credential, by reference: key bytes never leave the adapter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceCredential {
    /// The key-store alias of the private key.
    pub alias: String,
    /// The device's public static key.
    pub public_key: [u8; 32],
}

/// Holds one device keypair per master (D9.9). Open trait, object-safe.
pub trait CredentialStore: Send {
    /// Returns the credential for `master`, creating a keypair on first use.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Port`] when the store fails; no credential changes.
    fn ensure_device_key(&mut self, master: MasterId) -> Result<DeviceCredential, Error>;

    /// Forgets the credential for `master`. Absent credentials are not an error.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Port`] when the store fails; the credential may remain.
    fn forget(&mut self, master: MasterId) -> Result<(), Error>;
}

/// A stored event: the exact bytes, re-verified on load.
#[derive(Clone, Eq, PartialEq)]
pub struct CachedRecord {
    /// Chain position.
    pub seq: u64,
    /// The hash claimed at store time.
    pub hash: EventHash,
    /// The record bytes.
    pub bytes: Vec<u8>,
}

impl fmt::Debug for CachedRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CachedRecord")
            .field("seq", &self.seq)
            .field("hash", &self.hash)
            .field("len", &self.bytes.len())
            .finish()
    }
}

/// One cache mutation. Idempotent; never holds secrets (S3-3 §9.3).
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CacheWrite {
    /// Appends verified records of a session.
    Records {
        /// The master.
        master: MasterId,
        /// The session.
        session: SessionId,
        /// The records in chain order.
        records: Vec<CachedRecord>,
    },
    /// Advances the session-list feed cursor; shorthand for
    /// [`CacheWrite::Cursor`] on [`CursorScope::Sessions`].
    FeedCursor {
        /// The master.
        master: MasterId,
        /// The cursor.
        seq: u64,
    },
    /// Drops a session from the cache after an integrity failure.
    DropSession {
        /// The master.
        master: MasterId,
        /// The session.
        session: SessionId,
    },
    /// Advances a feed cursor; a lower value than the stored one is ignored.
    Cursor {
        /// The master.
        master: MasterId,
        /// The feed.
        scope: CursorScope,
        /// The cursor.
        cursor: u64,
    },
    /// Stores a catalog row unless the cache holds one with a higher or equal `change_seq`.
    Catalog {
        /// The master.
        master: MasterId,
        /// The row.
        row: CatalogRow,
    },
    /// Removes a catalog row the master tombstoned.
    CatalogRemoved {
        /// The master.
        master: MasterId,
        /// The row's key.
        key: CatalogKey,
    },
    /// Deletes everything cached for a master; its registry entry and outbox stay.
    PurgeMaster {
        /// The master.
        master: MasterId,
    },
}

/// What the cache holds for one master.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CachedMaster {
    /// The session-list feed cursor.
    pub feed_cursor: Option<u64>,
    /// Cached sessions with their records in chain order.
    pub sessions: Vec<(SessionId, Vec<CachedRecord>)>,
    /// Every stored feed cursor, the session-list one included.
    pub cursors: Vec<CachedCursor>,
    /// Cached catalog rows.
    pub catalog: Vec<CatalogRow>,
    /// Sessions that failed re-verification and were removed: refetch them.
    pub dropped: Vec<SessionId>,
}

/// Optional fast start and offline reading. Open trait, object-safe.
pub trait ClientCache: Send {
    /// Loads what is cached for `master`. Adapters re-verify each session's chain
    /// and remove one that fails, listing it in [`CachedMaster::dropped`].
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Port`] when the cache fails; the client then runs
    /// without it.
    fn load(&mut self, master: MasterId) -> Result<CachedMaster, Error>;

    /// Loads one cached session. `Ok(None)` means nothing usable is cached;
    /// [`CachedMaster::dropped`] semantics apply to a session that failed re-verification.
    ///
    /// # Errors
    ///
    /// As [`ClientCache::load`].
    fn load_session(
        &mut self,
        master: MasterId,
        session: SessionId,
    ) -> Result<Option<Vec<CachedRecord>>, Error> {
        let cached = self.load(master)?;
        Ok(cached
            .sessions
            .into_iter()
            .find(|(id, _)| *id == session)
            .map(|(_, records)| records))
    }

    /// Applies one write.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Port`] when the cache fails; the write may be lost,
    /// and the master remains the source of truth.
    fn apply(&mut self, write: CacheWrite) -> Result<(), Error>;
}

const _: () = {
    const fn assert_object<T: ?Sized + Send>() {}
    const fn assert_shared<T: ?Sized + Send + Sync>() {}
    assert_object::<dyn Entropy>();
    assert_object::<dyn Clock>();
    assert_object::<dyn CredentialStore>();
    assert_object::<dyn ClientCache>();
    assert_shared::<dyn ClientRegistry>();
    assert_shared::<dyn OutboxStore>();
};
