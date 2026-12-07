//! The per-device connection cap (S3-2 §8.2).

use std::time::{Duration, Instant};

use protocol::{RejectReason, WireCodec};

use crate::{
    client::{Boot, Client, device_key, hello},
    fixture::{Master, bounded},
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_ninth_connection_of_one_device_is_refused_busy_until_one_closes() {
    bounded(async {
        let master = Master::start().await;
        let cap = hn_code_master_endpoint::EndpointConfigParts::new("m", Vec::new())
            .max_connections_per_device;
        assert_eq!(cap, 8);
        let key = device_key();
        let mut live =
            vec![Client::paired_with_key(&master, WireCodec::Postcard, key.clone()).await];
        let boot = || {
            Client::boot(
                &master,
                key.clone(),
                hello(master.runtime.master_id(), WireCodec::Postcard),
            )
        };
        while live.len() < cap {
            live.push(boot().await.welcome());
        }
        let refused = boot().await.reject();
        assert_eq!(refused.code.reason(), Some(RejectReason::Busy));
        // Another device is not affected by this device's cap.
        drop(Client::paired(&master, WireCodec::Postcard).await);
        drop(live.pop());
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            match boot().await {
                Boot::Welcome(client) => {
                    live.push(*client);
                    break;
                }
                Boot::Reject(reject) => {
                    assert_eq!(reject.code.reason(), Some(RejectReason::Busy));
                    assert!(Instant::now() < until, "the closed slot was never released");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Boot::Closed => panic!("closed without an answer"),
            }
        }
        assert_eq!(live.len(), cap);
        drop(live);
        master.stop().await;
    })
    .await;
}
