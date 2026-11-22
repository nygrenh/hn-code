//! Fixtures: an isolated key store and registry, bounded waits.

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use key_store::{DeviceCredential, FileKeyStore, KeyStore};
use tau_client_runtime::re_exports::view::MasterPhase;
use tau_client_runtime::re_exports::{ClientConfig, MasterId};
use tau_client_runtime::re_exports::{ClientRegistry, MasterState, RegistryRecord};
use tau_client_runtime::{
    ClientHandle, ClientRuntime, ClientSnapshot, EventStream, KeyStoreCredentials, MasterKey,
    MemoryRegistry, RuntimeConfig, RuntimeEvent, RuntimeStores,
};
use tempfile::TempDir;

use crate::fake::FakeMaster;

/// Upper bound of every wait in these tests.
pub(crate) const BOUND: Duration = Duration::from_secs(10);

/// Runs a test body with a hard deadline, so a hang fails instead of blocking.
pub(crate) async fn bounded<F: Future<Output = ()>>(body: F) {
    tokio::time::timeout(Duration::from_secs(30), body)
        .await
        .expect("the test finished in time");
}

/// A private key store and an in-memory registry; the directory is removed on drop.
pub(crate) struct Fixture {
    pub(crate) keys: Arc<FileKeyStore>,
    pub(crate) registry: Arc<MemoryRegistry>,
    _dir: TempDir,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(FileKeyStore::open(dir.path().join("keys")).unwrap());
        Self {
            keys,
            registry: Arc::new(MemoryRegistry::new()),
            _dir: dir,
        }
    }

    pub(crate) async fn start(&self, config: RuntimeConfig) -> (ClientRuntime, EventStream) {
        let keys: Arc<dyn KeyStore> = self.keys.clone();
        let registry: Arc<dyn ClientRegistry> = self.registry.clone();
        let stores = RuntimeStores {
            registry: Some(registry),
            ..RuntimeStores::default()
        };
        ClientRuntime::start(config, keys, stores).await.unwrap()
    }

    /// Registers `fake` as an already paired master with a stored credential.
    pub(crate) fn paired_with(&self, fake: &FakeMaster) {
        let credential = DeviceCredential::generate(*fake.key().as_bytes()).unwrap();
        self.keys
            .put_device_credential(&KeyStoreCredentials::alias(fake.id()), &credential)
            .unwrap();
        fake.pair(*credential.device_keypair().public_key().as_bytes());
        self.registry
            .upsert_master(&record(fake.key(), "fake", vec![fake.url()], true))
            .unwrap();
    }
}

/// A registry entry for `key`, as a paired master has.
pub(crate) fn record(
    key: MasterKey,
    label: &str,
    endpoints: Vec<String>,
    auto_connect: bool,
) -> RegistryRecord {
    let id = key.master_id();
    RegistryRecord {
        master_key: *key.as_bytes(),
        label: label.to_owned(),
        endpoints,
        credential_alias: KeyStoreCredentials::alias(id).as_str().to_owned(),
        device_id: id_base::DeviceId::from_bytes([3; 32]),
        auto_connect,
        state: MasterState::Active,
        added_at: tau_client_runtime::re_exports::Timestamp::UNIX_EPOCH,
        last_ready_at: None,
    }
}

/// Fast reconnects, so tests finish quickly.
pub(crate) fn config() -> RuntimeConfig {
    RuntimeConfig {
        client: ClientConfig {
            client_kind: String::from("cli"),
            backoff_min: Duration::from_millis(50),
            backoff_max: Duration::from_millis(200),
            ..ClientConfig::default()
        },
        io_timeout: Duration::from_secs(2),
        handshake_timeout: Duration::from_secs(2),
        ..RuntimeConfig::default()
    }
}

pub(crate) fn deadline() -> Instant {
    Instant::now() + BOUND
}

pub(crate) fn phase(snapshot: &ClientSnapshot, master: MasterId) -> Option<MasterPhase> {
    snapshot
        .connection(master)
        .map(|connection| connection.phase)
}

/// Waits for a snapshot satisfying `wanted`.
pub(crate) async fn wait_for(
    handle: &mut ClientHandle,
    wanted: impl Fn(&ClientSnapshot) -> bool,
) -> Arc<ClientSnapshot> {
    let until = tokio::time::Instant::now() + BOUND;
    loop {
        let snapshot = handle.snapshot();
        if wanted(&snapshot) {
            return snapshot;
        }
        tokio::time::timeout_at(until, handle.changed())
            .await
            .expect("the snapshot changed in time")
            .unwrap();
    }
}

pub(crate) async fn wait_ready(handle: &mut ClientHandle, master: MasterId) {
    wait_for(handle, |snapshot| {
        phase(snapshot, master) == Some(MasterPhase::Ready)
    })
    .await;
}

/// Waits for the next event matching `wanted`, skipping others.
pub(crate) async fn wait_event<T>(
    events: &mut EventStream,
    mut wanted: impl FnMut(RuntimeEvent) -> Option<T>,
) -> T {
    let until = tokio::time::Instant::now() + BOUND;
    loop {
        let event = tokio::time::timeout_at(until, events.next())
            .await
            .expect("the event arrived in time")
            .expect("the runtime is running");
        if let Some(found) = wanted(event) {
            return found;
        }
    }
}
