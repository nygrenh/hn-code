//! The local admin socket (decision E-P3-1): mode 0600, `CreateInvite` only, and an invite
//! link a device can pair with.

use std::{
    os::unix::fs::PermissionsExt,
    sync::Arc,
    time::{Duration, Instant},
};

use hn_code_master_endpoint::{AdminSocket, ErrorKind, request_invite};
use id_base::InviteId;
use protocol::{ServerBody, WireCodec};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::{
    client::{Client, pair_body},
    fixture::{Master, bounded},
};

fn param<'a>(uri: &'a str, name: &str) -> Option<&'a str> {
    uri.strip_prefix("hn-code://pair?")?
        .split('&')
        .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
}

fn unhex<const N: usize>(text: &str) -> [u8; N] {
    let mut bytes = [0_u8; N];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(index * 2..index * 2 + 2).unwrap(), 16).unwrap();
    }
    bytes
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_admin_socket_is_private_and_its_invite_link_pairs_a_device() {
    bounded(async {
        let master = Master::start().await;
        let admin = AdminSocket::start(
            &master.data,
            Arc::clone(&master.runtime),
            master.connections(),
            vec![master.url.clone()],
        )
        .unwrap();
        let mode = std::fs::metadata(admin.path())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let deadline = Instant::now() + Duration::from_secs(10);
        let link = request_invite(admin.path(), "my phone", Duration::from_secs(600), deadline)
            .await
            .unwrap();
        assert!(
            !format!("{link:?}").contains("hn-code://"),
            "Debug redacts the link"
        );
        let uri = link.as_uri();
        let hex_key: String = master
            .key()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(param(uri, "key"), Some(hex_key.as_str()));
        let master_hex: String = master
            .runtime
            .master_id()
            .as_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(param(uri, "master"), Some(master_hex.as_str()));
        assert_eq!(param(uri, "label"), Some("my%20phone"));
        assert!(param(uri, "endpoint").is_some_and(|endpoint| endpoint.starts_with("ws%3A%2F%2F")));
        let invite: InviteId = param(uri, "invite").unwrap().parse().unwrap();
        let code = unhex::<16>(param(uri, "code").unwrap());
        let mut client = Client::unpaired(&master, WireCodec::Postcard).await;
        assert!(matches!(
            client.request(pair_body(invite, code)).await,
            ServerBody::Paired(_)
        ));

        let refused = request_invite(admin.path(), "x", Duration::from_secs(5), deadline)
            .await
            .unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::Invalid { field: "ttl" });
        let mut raw = tokio::net::UnixStream::connect(admin.path()).await.unwrap();
        raw.write_all(b"list-devices\n").await.unwrap();
        let mut answer = String::new();
        BufReader::new(raw).read_line(&mut answer).await.unwrap();
        assert!(
            answer.starts_with("err "),
            "only create-invite and revoke-device are served: {answer}"
        );

        let path = admin.path().to_path_buf();
        admin.shutdown().await.unwrap();
        assert!(!path.exists(), "the socket file is removed");
        let offline = request_invite(&path, "x", Duration::from_secs(60), deadline)
            .await
            .unwrap_err();
        assert_eq!(offline.kind(), ErrorKind::Io);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_data_dir_too_long_for_a_unix_socket_is_a_clear_invalid_error() {
    bounded(async {
        let master = Master::start().await;
        let long = master.data.join("d".repeat(120));
        std::fs::create_dir_all(&long).unwrap();
        let refused = AdminSocket::start(
            &long,
            Arc::clone(&master.runtime),
            master.connections(),
            Vec::new(),
        )
        .expect_err("the bind is refused");
        assert_eq!(
            refused.kind(),
            ErrorKind::Invalid {
                field: "admin_socket"
            }
        );
        assert!(refused.to_string().contains("shorter data directory"));
        assert!(!long.join("admin.sock").exists());
        let asked = request_invite(
            &long.join("admin.sock"),
            "phone",
            Duration::from_secs(600),
            Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert_eq!(
            asked.kind(),
            ErrorKind::Invalid {
                field: "admin_socket"
            }
        );
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_keeps_a_socket_that_took_the_place_of_its_own() {
    bounded(async {
        let master = Master::start().await;
        let start = || {
            AdminSocket::start(
                &master.data,
                Arc::clone(&master.runtime),
                master.connections(),
                vec![master.url.clone()],
            )
            .unwrap()
        };
        let old = start();
        let new = start();
        old.shutdown().await.unwrap();
        assert!(new.path().exists(), "another socket is not removed");
        let path = new.path().to_path_buf();
        new.shutdown().await.unwrap();
        assert!(!path.exists());
        master.stop().await;
    })
    .await;
}
