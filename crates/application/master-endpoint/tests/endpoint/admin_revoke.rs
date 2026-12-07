//! `revoke-device` over the admin socket (D-50): the local master may revoke the last
//! device, closes its live connections and refuses its reconnect.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use hn_code_master_endpoint::{AdminRevocation, AdminSocket, ErrorKind, request_revoke};
use protocol::{GoodbyeReason, RejectReason, WireCodec};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::{
    client::{Client, device_key, hello},
    devices::{connect, device_of, goodbye_then_close},
    fixture::{Master, bounded},
};

fn admin(master: &Master) -> AdminSocket {
    AdminSocket::start(
        &master.data,
        Arc::clone(&master.runtime),
        master.connections(),
        Vec::new(),
    )
    .unwrap()
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_admin_revoke_closes_the_device_and_refuses_its_reconnect() {
    bounded(async {
        let master = Master::start().await;
        let admin = admin(&master);
        let other_key = device_key();
        let mut other =
            Client::paired_with_key(&master, WireCodec::Postcard, other_key.clone()).await;
        let laptop_key = device_key();
        let mut laptop =
            Client::paired_with_key(&master, WireCodec::Json, laptop_key.clone()).await;
        let mut second = connect(&master, laptop_key.clone()).await;
        let laptop_id = device_of(&laptop_key);

        let revoked = request_revoke(admin.path(), laptop_id, deadline())
            .await
            .unwrap();
        assert_eq!(revoked, AdminRevocation::Revoked);
        assert_eq!(
            goodbye_then_close(&mut laptop).await,
            GoodbyeReason::REVOKED
        );
        assert_eq!(
            goodbye_then_close(&mut second).await,
            GoodbyeReason::REVOKED
        );
        let reject = Client::boot(
            &master,
            laptop_key,
            hello(master.runtime.master_id(), WireCodec::Postcard),
        )
        .await
        .reject();
        assert_eq!(reject.code.reason(), Some(RejectReason::Unauthorized));
        assert_eq!(reject.message, "revoked");
        // Another device stays connected.
        assert!(!other.closes_within(Duration::from_millis(200)).await);

        let again = request_revoke(admin.path(), laptop_id, deadline())
            .await
            .unwrap();
        assert_eq!(again, AdminRevocation::AlreadyRevoked);
        let unknown = request_revoke(admin.path(), device_of(&device_key()), deadline())
            .await
            .unwrap();
        assert_eq!(unknown, AdminRevocation::UnknownDevice);

        drop(other);
        admin.shutdown().await.unwrap();
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_admin_may_revoke_the_last_device() {
    bounded(async {
        let master = Master::start().await;
        let admin = admin(&master);
        let only_key = device_key();
        let mut only =
            Client::paired_with_key(&master, WireCodec::Postcard, only_key.clone()).await;
        let revoked = request_revoke(admin.path(), device_of(&only_key), deadline())
            .await
            .unwrap();
        assert_eq!(revoked, AdminRevocation::Revoked);
        assert_eq!(goodbye_then_close(&mut only).await, GoodbyeReason::REVOKED);
        admin.shutdown().await.unwrap();
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_malformed_revoke_is_refused_and_an_absent_master_is_io() {
    bounded(async {
        let master = Master::start().await;
        let admin = admin(&master);
        let mut raw = tokio::net::UnixStream::connect(admin.path()).await.unwrap();
        raw.write_all(b"revoke-device not-an-id\n").await.unwrap();
        let mut answer = String::new();
        BufReader::new(raw).read_line(&mut answer).await.unwrap();
        assert_eq!(answer, "err invalid request\n");

        let path = admin.path().to_path_buf();
        admin.shutdown().await.unwrap();
        let offline = request_revoke(&path, device_of(&device_key()), deadline())
            .await
            .unwrap_err();
        assert_eq!(offline.kind(), ErrorKind::Io);
        master.stop().await;
    })
    .await;
}
