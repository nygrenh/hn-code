//! Heartbeat versus idle (S3-2 §5.6, §7.3 row 3).

use std::time::{Duration, Instant};

use id_base::SessionId;
use protocol::{
    CatalogChange, ClientBody, GoodbyeReason, Ping, ServerBody, SubId, SubscribeSessionList,
    WireCodec,
};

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

/// Pings every third of the idle period until `feed` carries a session upsert.
async fn ping_until_upsert(client: &mut Client, feed: SubId) -> SessionId {
    let mut nonce = 1_000;
    loop {
        nonce += 1;
        client
            .send(ClientBody::Ping(Ping { nonce }), SubId(0))
            .await;
        let until = Instant::now() + Duration::from_millis(u64::from(IDLE_MS) / 3);
        while let Incoming::Frame(header, body) = client.next_until(until).await {
            match body {
                ServerBody::SessionListChanges(changes) if header.sub == feed => {
                    let upsert = changes
                        .changes
                        .iter()
                        .find_map(|entry| match &entry.change {
                            CatalogChange::SessionUpsert(row) => Some(row.session_id),
                            _ => None,
                        });
                    if let Some(session) = upsert {
                        return session;
                    }
                }
                ServerBody::Goodbye(goodbye) => panic!("closed while subscribed: {goodbye:?}"),
                _ => {}
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pings_keep_a_subscribed_connection_alive_and_its_feed_live_past_five_idle_periods() {
    bounded(async {
        let master = Master::start_with(|parts| parts.min_idle_ms = IDLE_MS).await;
        let mut other = Client::paired(&master, WireCodec::Postcard).await;
        let (invite, code) = crate::client::invite(&master).await;
        let mut client = with_idle(&master, IDLE_MS).await;
        assert!(matches!(
            client.request(crate::client::pair_body(invite, code)).await,
            ServerBody::Paired(_)
        ));
        let feed = SubId(1);
        let list = ClientBody::SubscribeSessionList(SubscribeSessionList {
            from: None,
            project_id: None,
            include_archived: protocol::Archived::Yes,
        });
        crate::streaming::subscribed(&mut client, feed, list).await;
        while !matches!(client.push(feed).await, ServerBody::Live(_)) {}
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
        // The feed still delivers while pings continue: another client's session arrives.
        let (created, seen) = tokio::join!(
            crate::session(&master, &mut other),
            ping_until_upsert(&mut client, feed)
        );
        assert_eq!(created, seen);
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
