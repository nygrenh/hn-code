//! The master registry port: which masters this device knows (S3-3 §9).
use crate::prelude::*;

use id_base::{DeviceId, MasterId};
use time_base::Timestamp;

/// Whether a master still accepts this device.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MasterState {
    /// Paired and usable.
    Active,
    /// The master refused this device as revoked; kept for display only.
    Revoked,
}

/// One registered master. Holds no secret: the device key lives in the key store.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RegistryRecord {
    /// The master's pinned Noise static public key; the id derives from it.
    pub master_key: [u8; 32],
    /// Display label, 1 to 64 bytes.
    pub label: String,
    /// Endpoints tried in order, 1 to 8.
    pub endpoints: Vec<String>,
    /// The key-store alias of this device's key for the master.
    pub credential_alias: String,
    /// This device's identity under the master.
    pub device_id: DeviceId,
    /// Whether the runtime connects on start.
    pub auto_connect: bool,
    /// Whether the master still accepts this device.
    pub state: MasterState,
    /// When the master was added.
    pub added_at: Timestamp,
    /// When a connection last reached Ready.
    pub last_ready_at: Option<Timestamp>,
}

impl RegistryRecord {
    /// The master's identity, derived from the pinned key.
    #[must_use]
    pub fn master_id(&self) -> MasterId {
        MasterId::from_static_pub(&self.master_key)
    }
}

/// Persists the master registry. Open trait, object-safe.
///
/// Methods block on I/O; the runtime calls them on its blocking pool and owns
/// the deadline.
pub trait ClientRegistry: Send + Sync {
    /// Every registered master.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the store fails; nothing changes.
    fn masters(&self) -> Result<Vec<RegistryRecord>, Error>;

    /// Inserts the master or replaces its entry.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Invalid`] for a value out of bounds, [`ErrorKind::PortConflict`]
    /// when another master uses the credential alias, [`ErrorKind::Port`] when the
    /// store fails. On error the previous entry stays.
    fn upsert_master(&self, record: &RegistryRecord) -> Result<(), Error>;

    /// Records that a connection reached Ready at `at`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::PortConflict`] for an unknown master, [`ErrorKind::Port`] when
    /// the store fails; nothing changes.
    fn record_ready(&self, master: MasterId, at: Timestamp) -> Result<(), Error>;

    /// Marks the master revoked and deletes its cached data and outbox; the entry stays.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::PortConflict`] for an unknown master, [`ErrorKind::Port`] when
    /// the store fails; nothing changes.
    fn revoke_master(&self, master: MasterId) -> Result<(), Error>;

    /// Removes the master with everything stored for it. Absent masters are not an error.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the store fails; nothing changes.
    fn remove_master(&self, master: MasterId) -> Result<(), Error>;
}
