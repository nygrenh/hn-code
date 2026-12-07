//! `hn-code-master devices list|revoke`: the local revoke of the last device through a running
//! master or offline, read-only listing while a master runs, and the refusals.

use crate::{common::Dirs, e2e::pair};

/// `(id, state)` of each listed device.
fn listed(stdout: &str) -> Vec<(String, String)> {
    stdout
        .lines()
        .map(|line| {
            let mut fields = line.split('\t');
            let id = fields.next().unwrap().to_owned();
            let state = fields.next().unwrap().to_owned();
            assert_eq!(fields.count(), 2, "id state kind name: {line}");
            (id, state)
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_master_revokes_the_last_device_over_its_admin_socket() {
    let dirs = Dirs::new();
    let master = dirs.start_master("master").await;
    assert_eq!(pair(&dirs).await.code, 0, "{}", dirs.logs());

    let running = dirs.master(&["devices", "list"]).await;
    assert_eq!(running.code, 0, "{running:?}");
    let devices = listed(&running.stdout);
    assert_eq!(devices.len(), 1, "{running:?}");
    let (id, state) = devices[0].clone();
    assert_eq!(state, "active");
    let before = dirs.cli(&["--json", "projects", "ls"], "").await;
    assert_eq!(before.code, 0, "{before:?}");

    let revoked = dirs.master(&["devices", "revoke", &id]).await;
    assert_eq!(revoked.code, 0, "{revoked:?}");
    assert_eq!(revoked.stdout, format!("revoked {id}\n"));
    let again = dirs.master(&["devices", "revoke", &id]).await;
    assert_eq!(again.code, 0, "{again:?}");
    assert_eq!(again.stdout, format!("already revoked {id}\n"));
    let unknown = dirs.master(&["devices", "revoke", &"ab".repeat(32)]).await;
    assert_eq!(unknown.code, 1, "{unknown:?}");
    assert!(unknown.stderr.contains("(unknown_device)"), "{unknown:?}");
    let malformed = dirs.master(&["devices", "revoke", "phone"]).await;
    assert_eq!(malformed.code, 2, "{malformed:?}");
    // The revoked device's reconnect is refused.
    let after = dirs.cli(&["--json", "projects", "ls"], "").await;
    assert_ne!(after.code, 0, "{after:?}");
    let listed_after = dirs.master(&["devices", "list"]).await;
    assert_eq!(
        listed(&listed_after.stdout),
        vec![(id, String::from("revoked"))]
    );
    assert!(master.terminate().await.success());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_local_cli_revokes_the_last_device_offline() {
    let dirs = Dirs::new();
    let master = dirs.start_master("master").await;
    assert_eq!(pair(&dirs).await.code, 0, "{}", dirs.logs());
    let running = dirs.master(&["devices", "list"]).await;
    let (id, _state) = listed(&running.stdout)[0].clone();
    assert!(master.terminate().await.success());

    let revoked = dirs.master(&["devices", "revoke", &id]).await;
    assert_eq!(revoked.code, 0, "{revoked:?}");
    assert_eq!(revoked.stdout, format!("revoked {id}\n"));
    let again = dirs.master(&["devices", "revoke", &id]).await;
    assert_eq!(again.code, 0, "{again:?}");
    assert_eq!(again.stdout, format!("already revoked {id}\n"));
    let after = dirs.master(&["devices", "list"]).await;
    assert_eq!(listed(&after.stdout), vec![(id, String::from("revoked"))]);
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_and_malformed_device_ids_are_refused() {
    let dirs = Dirs::new();
    let master = dirs.start_master("master").await;
    assert!(master.terminate().await.success());

    let unknown = dirs.master(&["devices", "revoke", &"ab".repeat(32)]).await;
    assert_eq!(unknown.code, 1, "{unknown:?}");
    assert!(unknown.stderr.contains("(unknown_device)"), "{unknown:?}");
    let malformed = dirs.master(&["devices", "revoke", "phone"]).await;
    assert_eq!(malformed.code, 2, "{malformed:?}");
    assert!(malformed.stderr.contains("(usage)"), "{malformed:?}");
    let empty = dirs.master(&["devices", "list"]).await;
    assert_eq!((empty.code, empty.stdout.as_str()), (0, ""), "{empty:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_need_a_master_database() {
    let dirs = Dirs::new();
    let missing = dirs.master(&["devices", "list"]).await;
    assert_eq!(missing.code, 4, "{missing:?}");
    assert!(missing.stderr.contains("no master database"), "{missing:?}");
}
