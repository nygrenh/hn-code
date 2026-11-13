//! Heartbeat versus idle (S3-2 §5.6, §7.3 row 3).

use std::time::{Duration, Instant};

use protocol::{ClientBody, GoodbyeReason, Ping, ServerBody, WireCodec};

use crate::{
    client::{Client, Incoming, device_key, hello},
    fixture::{Master, bounded},
};

const IDLE_MS: u32 = 300;

async fn with_idle(master: &Master, idle_ms: u32) -> Client {
    let mut request = hello(master.runtime.master_id(), WireCodec::Postcard);
    request.idle_ms = idle_ms;
    Client::boot(master, device_key(), request).await.welcome()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pings_keep_an_idle_connection_alive_and_silence_ends_it_with_goodbye_idle() {
    bounded(async {
        let master = Master::start_with(|parts| parts.min_idle_ms = IDLE_MS).await;
        let mut client = with_idle(&master, IDLE_MS).await;
        assert_eq!(client.welcome.as_ref().unwrap().limits.idle_ms, IDLE_MS);
        let started = Instant::now();
        let mut nonce = 0;
        while started.elapsed() < Duration::from_millis(u64::from(IDLE_MS) * 5) {
            nonce += 1;
            match client.request(ClientBody::Ping(Ping { nonce })).await {
                ServerBody::Pong(pong) => assert_eq!(pong.nonce, nonce),
                other => panic!("expected a pong, got {other:?}"),
            }
            tokio::time::sleep(Duration::from_millis(u64::from(IDLE_MS) / 3)).await;
        }
        let silent = Instant::now();
        match client.next().await {
            Incoming::Frame(_, ServerBody::Goodbye(goodbye)) => {
                assert_eq!(goodbye.reason, GoodbyeReason::IDLE);
            }
            other => panic!("expected goodbye idle, got {other:?}"),
        }
        let waited = silent.elapsed();
        assert!(
            waited >= Duration::from_millis(u64::from(IDLE_MS) / 2),
            "not before idle: {waited:?}"
        );
        assert!(
            waited < Duration::from_millis(u64::from(IDLE_MS) * 4),
            "near idle: {waited:?}"
        );
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_requested_idle_timeout_is_clamped() {
    bounded(async {
        let master = Master::start().await;
        let short = with_idle(&master, 10).await;
        assert_eq!(
            short.welcome.as_ref().unwrap().limits.idle_ms,
            protocol::MIN_IDLE_MS
        );
        let long = with_idle(&master, 10_000_000).await;
        let limits = long.welcome.as_ref().unwrap().limits;
        assert_eq!(limits.idle_ms, protocol::MAX_IDLE_MS);
        assert_eq!(limits.ping_interval_ms, protocol::MAX_IDLE_MS / 3);
        master.stop().await;
    })
    .await;
}
