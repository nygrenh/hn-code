//! The device stores a runtime runs with: registry, durable outbox and cache.
use crate::prelude::*;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use client_state::{ClientCache, ClientRegistry, MasterState, OutboxStore, RegistryRecord};
use id_base::MasterId;
use time_base::Timestamp;

/// Ports the binaries compose, for example one `client.db` adapter behind all three.
///
/// Every port blocks; the runtime calls it on its blocking pool, one call at a
/// time and in effect order. A missing registry is held in memory, a missing
/// outbox store keeps the outbox in memory (UIs get `OutboxVolatile`), and
/// without a cache nothing is cached.
#[derive(Default)]
pub struct RuntimeStores {
    /// Which masters this device knows.
    pub registry: Option<Arc<dyn ClientRegistry>>,
    /// Durable outbox shared with other runtimes of this device.
    pub outbox: Option<Arc<dyn OutboxStore>>,
    /// Offline cache of catalog rows, cursors and session records.
    pub cache: Option<Box<dyn ClientCache>>,
}

impl fmt::Debug for RuntimeStores {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeStores")
            .field("registry", &self.registry.is_some())
            .field("outbox", &self.outbox.is_some())
            .field("cache", &self.cache.is_some())
            .finish()
    }
}

/// An in-memory [`ClientRegistry`]: lost when the process exits.
#[derive(Debug, Default)]
pub struct MemoryRegistry {
    entries: Mutex<BTreeMap<MasterId, RegistryRecord>>,
}

impl MemoryRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    fn with<T>(&self, work: impl FnOnce(&mut BTreeMap<MasterId, RegistryRecord>) -> T) -> T {
        // The map is valid after any panic: every write is a single insert or remove.
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        work(&mut entries)
    }
}

fn unknown() -> client_state::Error {
    client_state::Error::port_conflict(
        "client_registry",
        client_runtime_err!(UnknownMaster, "master is not registered"),
    )
}

impl ClientRegistry for MemoryRegistry {
    fn masters(&self) -> Result<Vec<RegistryRecord>, client_state::Error> {
        Ok(self.with(|entries| entries.values().cloned().collect()))
    }

    fn upsert_master(&self, record: &RegistryRecord) -> Result<(), client_state::Error> {
        self.with(|entries| entries.insert(record.master_id(), record.clone()));
        Ok(())
    }

    fn record_ready(&self, master: MasterId, at: Timestamp) -> Result<(), client_state::Error> {
        self.with(|entries| match entries.get_mut(&master) {
            Some(record) => {
                record.last_ready_at = Some(at);
                Ok(())
            }
            None => Err(unknown()),
        })
    }

    fn revoke_master(&self, master: MasterId) -> Result<(), client_state::Error> {
        self.with(|entries| match entries.get_mut(&master) {
            Some(record) => {
                record.state = MasterState::Revoked;
                Ok(())
            }
            None => Err(unknown()),
        })
    }

    fn remove_master(&self, master: MasterId) -> Result<(), client_state::Error> {
        self.with(|entries| entries.remove(&master));
        Ok(())
    }
}

const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<RuntimeStores>();
};
