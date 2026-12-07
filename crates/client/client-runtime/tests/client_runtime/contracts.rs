//! Auto-trait contracts and secret redaction.

use std::sync::Arc;

use hn_code_client_runtime::re_exports::view::{DeviceKind, PairingSecret, PairingTicket};
use hn_code_client_runtime::re_exports::{ClientRegistry, OutboxStore};
use hn_code_client_runtime::{
    ClientHandle, ClientRuntime, ClientSnapshot, EventStream, Invite, KeyStoreCredentials,
    MasterKey, RuntimeConfig, RuntimeEvent, RuntimeStores,
};
use id_base::InviteId;
use key_store::{DeviceCredential, KeyStore};

use crate::common::{Fixture, bounded, deadline};

const _: () = {
    const fn send_sync<T: Send + Sync>() {}
    const fn send<T: Send>() {}
    const fn clone<T: Clone>() {}
    send_sync::<ClientHandle>();
    clone::<ClientHandle>();
    send_sync::<ClientRuntime>();
    send_sync::<ClientSnapshot>();
    send_sync::<RuntimeEvent>();
    send_sync::<KeyStoreCredentials>();
    send_sync::<Arc<dyn ClientRegistry>>();
    send_sync::<Arc<dyn OutboxStore>>();
    send::<RuntimeStores>();
    send::<EventStream>();
    send_sync::<RuntimeConfig>();
};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn invite_debug_redacts_the_pairing_code() {
    let code = [0xc7; 16];
    let invite = Invite {
        master_key: MasterKey::from_bytes([1; 32]),
        label: String::from("home"),
        endpoints: vec![String::from("ws://127.0.0.1:1")],
        ticket: PairingTicket {
            invite_id: InviteId::from_bytes([2; 16]),
            code: PairingSecret::from_bytes(code),
            device_name: String::from("laptop"),
            device_kind: DeviceKind::Cli,
        },
    };
    let debug = format!("{invite:?}");
    assert!(debug.contains("redacted"), "{debug}");
    assert!(!debug.contains("199"), "{debug}");
    assert!(!debug.to_lowercase().contains(&hex(&code)), "{debug}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn runtime_and_credential_debug_never_show_private_keys() {
    bounded(async {
        let fixture = Fixture::new();
        let master = MasterKey::from_bytes([4; 32]);
        let credential = DeviceCredential::generate(*master.as_bytes()).unwrap();
        fixture
            .keys
            .put_device_credential(&KeyStoreCredentials::alias(master.master_id()), &credential)
            .unwrap();
        fixture
            .registry
            .upsert_master(&crate::common::record(
                master,
                "home",
                vec![String::from("ws://127.0.0.1:1")],
                false,
            ))
            .unwrap();
        let private = hex(credential.device_keypair().private_key());
        let keys: Arc<dyn KeyStore> = fixture.keys.clone();
        let credentials = KeyStoreCredentials::new(keys);
        let (runtime, _events) = fixture.start(crate::common::config()).await;
        let handle = runtime.handle();
        for debug in [
            format!("{credentials:?}"),
            format!("{runtime:?}"),
            format!("{handle:?}"),
            format!("{:?}", handle.snapshot()),
            format!("{master:?}"),
        ] {
            assert!(!debug.is_empty());
            assert!(!debug.to_lowercase().contains(&private), "{debug}");
        }
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}
