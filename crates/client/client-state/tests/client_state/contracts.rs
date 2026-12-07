//! Compile-time contracts, the sans-I/O dependency rule and port shapes.

use std::process::Command;

use hn_code_client_state::view::{
    BlobText, ClientEvent, ConnectionView, Intent, IntentStatus, InviteParts, SessionListView,
    SessionView, TurnView, WorkItemDetailView,
};
use hn_code_client_state::{
    CacheWrite, CachedMaster, ClientCache, ClientState, CredentialStore, DeviceCredential, Effect,
    Entropy, Error, Input, OsEntropy,
};
use id_base::MasterId;

const fn assert_send<T: Send>() {}
const fn assert_send_sync<T: Send + Sync + 'static>() {}

const _: () = {
    assert_send::<ClientState>();
    assert_send::<Input>();
    assert_send::<Effect>();
    assert_send::<Box<dyn Entropy>>();
    assert_send::<Box<dyn CredentialStore>>();
    assert_send::<Box<dyn ClientCache>>();
    assert_send_sync::<SessionView>();
    assert_send_sync::<TurnView>();
    assert_send_sync::<SessionListView>();
    assert_send_sync::<ConnectionView>();
    assert_send_sync::<ClientEvent>();
    assert_send_sync::<IntentStatus>();
    assert_send_sync::<Intent>();
    assert_send_sync::<Error>();
    assert_send_sync::<BlobText>();
    assert_send_sync::<InviteParts>();
    assert_send_sync::<WorkItemDetailView>();
};

/// Crates a sans-I/O core must not reach, directly or transitively.
const FORBIDDEN: [&str; 11] = [
    "tokio",
    "mio",
    "hn-code-runtime-base",
    "hn-code-crypto",
    "hn-code-crypto-base",
    "hn-code-key-store",
    "hn-code-secure-channel",
    "hn-code-transport-base",
    "hn-code-transport-client",
    "hn-code-transport-server",
    "snow",
];

#[test]
fn dependency_tree_has_no_runtime_transport_crypto_or_key_store() {
    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    let output = Command::new(env!("CARGO"))
        .args([
            "tree",
            "--offline",
            "--edges",
            "normal",
            "--prefix",
            "none",
            "--manifest-path",
            manifest,
        ])
        .output()
        .expect("cargo tree runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let tree = String::from_utf8(output.stdout).expect("utf-8");
    assert!(tree.contains("hn-code-client-state"), "{tree}");
    for line in tree.lines() {
        let name = line.split_whitespace().next().unwrap_or_default();
        assert!(!FORBIDDEN.contains(&name), "forbidden dependency: {line}");
    }
}

#[test]
fn os_entropy_gives_distinct_keys() {
    let mut entropy = OsEntropy;
    let first = entropy.idempotency_key().unwrap();
    let second = entropy.idempotency_key().unwrap();
    assert_ne!(first, second);
}

/// A minimal adapter proves the P6 ports are implementable as declared.
struct MemoryPorts {
    writes: Vec<CacheWrite>,
}

impl CredentialStore for MemoryPorts {
    fn ensure_device_key(&mut self, _master: MasterId) -> Result<DeviceCredential, Error> {
        Ok(DeviceCredential {
            alias: String::from("device"),
            public_key: [0; 32],
        })
    }

    fn forget(&mut self, _master: MasterId) -> Result<(), Error> {
        Ok(())
    }
}

impl ClientCache for MemoryPorts {
    fn load(&mut self, _master: MasterId) -> Result<CachedMaster, Error> {
        Ok(CachedMaster::default())
    }

    fn apply(&mut self, write: CacheWrite) -> Result<(), Error> {
        self.writes.push(write);
        Ok(())
    }
}

#[test]
fn ports_are_object_safe_and_implementable() {
    let master = MasterId::from_bytes([1; 32]);
    let mut store: Box<dyn CredentialStore> = Box::new(MemoryPorts { writes: Vec::new() });
    assert_eq!(store.ensure_device_key(master).unwrap().alias, "device");
    let mut cache: Box<dyn ClientCache> = Box::new(MemoryPorts { writes: Vec::new() });
    assert_eq!(cache.load(master).unwrap(), CachedMaster::default());
    cache
        .apply(CacheWrite::FeedCursor { master, seq: 1 })
        .unwrap();
}
