//! The master registry: which masters this client knows and how to reach them.
//!
//! P3 keeps it behind [`RegistryStore`] with an in-memory adapter; the durable
//! `client.db` adapter replaces it in P6.
use crate::prelude::*;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Mutex, PoisonError};

use client_state::view::PairingTicket;
use id_base::MasterId;

/// A master's Noise static public key, pinned from an invite.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MasterKey([u8; 32]);

impl MasterKey {
    /// Wraps key bytes taken from an invite.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// The key bytes.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// The identity this key derives (S3-1 §7.2).
    pub fn master_id(&self) -> MasterId {
        MasterId::from_static_pub(&self.0)
    }
}

impl From<[u8; 32]> for MasterKey {
    fn from(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
}

impl fmt::Debug for MasterKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "MasterKey({})",
            self.master_id().to_short_string()
        )
    }
}

/// One known master. The id always derives from the pinned key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MasterEntry {
    id: MasterId,
    key: MasterKey,
    label: String,
    endpoints: Vec<String>,
    auto_connect: bool,
}

impl MasterEntry {
    /// An entry for the master holding `key`, connected on start.
    pub fn new(key: MasterKey, label: impl Into<String>, endpoints: Vec<String>) -> Self {
        Self {
            id: key.master_id(),
            key,
            label: label.into(),
            endpoints,
            auto_connect: true,
        }
    }

    /// Whether the runtime connects as soon as the entry is loaded.
    #[must_use]
    pub fn with_auto_connect(mut self, auto_connect: bool) -> Self {
        self.auto_connect = auto_connect;
        self
    }

    /// The master's identity.
    pub fn id(&self) -> MasterId {
        self.id
    }

    /// The pinned static key.
    pub fn key(&self) -> MasterKey {
        self.key
    }

    /// Display label.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Endpoints, tried in order.
    pub fn endpoints(&self) -> &[String] {
        &self.endpoints
    }

    /// Whether to connect on start.
    pub fn auto_connect(&self) -> bool {
        self.auto_connect
    }
}

/// An invite the UI collected (paste, QR or argument). Debug redacts the code.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Invite {
    /// The master's pinned static key.
    pub master_key: MasterKey,
    /// Local label.
    pub label: String,
    /// Endpoints to try, in order.
    pub endpoints: Vec<String>,
    /// What to redeem once the master answers unpaired.
    pub ticket: PairingTicket,
}

/// Persists [`MasterEntry`]s. Open trait, object-safe.
///
/// Methods block (file or database I/O); the runtime calls them on its
/// blocking pool and owns any deadline.
pub trait RegistryStore: Send + Sync + fmt::Debug {
    /// Every stored entry.
    ///
    /// # Errors
    ///
    /// Any adapter failure, as [`ErrorKind::LocalStore`]; nothing changes.
    fn load(&self) -> Result<Vec<MasterEntry>, Error>;

    /// Inserts or replaces the entry with the same id.
    ///
    /// # Errors
    ///
    /// Any adapter failure, as [`ErrorKind::LocalStore`]; the previous entry stays.
    fn save(&self, entry: &MasterEntry) -> Result<(), Error>;

    /// Removes an entry. Absent entries are not an error.
    ///
    /// # Errors
    ///
    /// Any adapter failure, as [`ErrorKind::LocalStore`]; the entry may remain.
    fn remove(&self, master: MasterId) -> Result<(), Error>;
}

/// An in-memory [`RegistryStore`]: lost when the process exits.
#[derive(Debug, Default)]
pub struct MemoryRegistry {
    entries: Mutex<BTreeMap<MasterId, MasterEntry>>,
}

impl MemoryRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }
}

impl RegistryStore for MemoryRegistry {
    fn load(&self) -> Result<Vec<MasterEntry>, Error> {
        // The map is valid after any panic: every write is a single insert or remove.
        let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(entries.values().cloned().collect())
    }

    fn save(&self, entry: &MasterEntry) -> Result<(), Error> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries.insert(entry.id(), entry.clone());
        Ok(())
    }

    fn remove(&self, master: MasterId) -> Result<(), Error> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries.remove(&master);
        Ok(())
    }
}

const _: () = {
    const fn assert_object<T: ?Sized + Send + Sync>() {}
    assert_object::<dyn RegistryStore>();
};
