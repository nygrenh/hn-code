//! `hn-code-client-runtime` against this endpoint: another device revokes it, its live
//! connection gets `Goodbye{revoked}` and the runtime stops in `Revoked`.

use std::time::Duration;

use client_runtime::re_exports::{ClientConfig, view::MasterPhase};
use protocol::{ClientBody, IsSelf, ListDevices, RevokeDevice, ServerBody, WireCodec};

use crate::{
    client::Client,
    e2e::{BOUND, Connected},
    fixture::{Master, bounded},
    key,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_runtime_revoked_by_another_device_is_closed_and_stays_revoked() {
    bounded(async {
        let master = Master::start().await;
        let mut admin = Client::paired(&master, WireCodec::Postcard).await;
        let mut laptop = Connected::start(
            &master,
            ClientConfig {
                client_kind: String::from("cli"),
                backoff_min: Duration::from_millis(50),
                backoff_max: Duration::from_millis(200),
                ..ClientConfig::default()
            },
        )
        .await;
        let ServerBody::DeviceList(list) =
            admin.request(ClientBody::ListDevices(ListDevices {})).await
        else {
            panic!("expected a device list");
        };
        let laptop_id = list
            .devices
            .iter()
            .find(|device| device.this_connection == IsSelf::No)
            .expect("the runtime's device is listed")
            .device_id;
        let reply = admin
            .request(ClientBody::RevokeDevice(RevokeDevice {
                device_id: laptop_id,
                idempotency_key: key(),
            }))
            .await;
        assert!(matches!(reply, ServerBody::DeviceUpdated(_)), "{reply:?}");
        let until = tokio::time::Instant::now() + BOUND;
        loop {
            let phase = laptop
                .handle
                .snapshot()
                .connection(laptop.master_id)
                .map(|connection| connection.phase);
            if phase == Some(MasterPhase::Revoked) {
                break;
            }
            tokio::time::timeout_at(until, laptop.handle.changed())
                .await
                .expect("revoked in time")
                .unwrap();
        }
        // Revoked is terminal: no reconnect brings the runtime back to Ready.
        tokio::time::sleep(Duration::from_millis(500)).await;
        let phase = laptop
            .handle
            .snapshot()
            .connection(laptop.master_id)
            .map(|connection| connection.phase);
        assert_eq!(phase, Some(MasterPhase::Revoked));
        laptop.stop().await;
        master.stop().await;
    })
    .await;
}
