//! `hn-code-master invite` offline and against a running master.

use crate::common::Dirs;

/// The value of `name` in a `hn-code://pair?…` query.
fn param<'a>(uri: &'a str, name: &str) -> Option<&'a str> {
    uri.strip_prefix("hn-code://pair?")?
        .split('&')
        .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
}

#[tokio::test(flavor = "multi_thread")]
async fn invite_offline_prints_only_a_pair_uri_and_keeps_the_identity() {
    let dirs = Dirs::new();
    let first = dirs
        .master(&[
            "invite",
            "--label",
            "my phone",
            "--endpoint",
            "ws://127.0.0.1:4999",
        ])
        .await;
    assert_eq!(first.code, 0, "{first:?}");
    let uri = first.stdout.trim_end();
    assert_eq!(first.stdout.lines().count(), 1, "{first:?}");
    assert!(uri.starts_with("hn-code://pair?"), "{first:?}");
    assert_eq!(param(uri, "endpoint"), Some("ws%3A%2F%2F127.0.0.1%3A4999"));
    assert_eq!(param(uri, "label"), Some("my%20phone"));
    assert_eq!(param(uri, "code").map(str::len), Some(32));
    // The first start created the identity; a second offline invite reuses it.
    let second = dirs
        .master(&["invite", "--endpoint", "ws://127.0.0.1:4999"])
        .await;
    assert_eq!(second.code, 0, "{second:?}");
    let again = second.stdout.trim_end();
    assert_eq!(param(again, "master"), param(uri, "master"));
    assert_eq!(param(again, "key"), param(uri, "key"));
    assert_ne!(param(again, "invite"), param(uri, "invite"));
    assert_ne!(param(again, "code"), param(uri, "code"));
    // Nothing is left locked or bound.
    assert!(!dirs.data().join("admin.sock").exists());
    let code = param(uri, "code").unwrap();
    assert!(!dirs.logs().contains(code), "the invite code was logged");
}

#[tokio::test(flavor = "multi_thread")]
async fn invite_offline_without_an_endpoint_uses_the_listen_address() {
    let dirs = Dirs::new();
    let mut command = tokio::process::Command::new(crate::common::MASTER_EXE);
    dirs.master_env(&mut command);
    let output = tokio::time::timeout(
        crate::common::RUN_BOUND,
        command
            .args(["invite"])
            .env("HN_CODE_LISTEN", "127.0.0.1:4777")
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(output.status.success(), "{output:?}");
    let uri = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        param(uri.trim_end(), "endpoint"),
        Some("ws%3A%2F%2F127.0.0.1%3A4777")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn invite_rejects_a_ttl_out_of_range_as_usage() {
    let dirs = Dirs::new();
    for ttl in ["59", "901"] {
        let run = dirs.master(&["invite", "--ttl", ttl]).await;
        assert_eq!(run.code, 2, "{run:?}");
        assert!(run.stdout.is_empty(), "{run:?}");
        assert!(run.stderr.contains("(usage)"), "{run:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn invite_against_a_running_master_uses_its_admin_socket() {
    let dirs = Dirs::new();
    let master = dirs.start_master("master").await;
    let run = dirs.master(&["invite", "--label", "laptop"]).await;
    assert_eq!(run.code, 0, "{run:?}");
    let uri = run.stdout.trim_end();
    assert_eq!(run.stdout.lines().count(), 1, "{run:?}");
    // The running master advertises the port it actually bound.
    let endpoint = param(uri, "endpoint").unwrap();
    assert!(
        endpoint.starts_with("ws%3A%2F%2F127.0.0.1%3A") && !endpoint.ends_with("%3A0"),
        "{uri}"
    );
    assert_eq!(param(uri, "label"), Some("laptop"));
    let status = master.terminate().await;
    assert!(status.success(), "{status}");
    assert!(!dirs.data().join("admin.sock").exists());
    let code = param(uri, "code").unwrap();
    assert!(!dirs.logs().contains(code), "the invite code was logged");
}

#[tokio::test(flavor = "multi_thread")]
async fn background_reuses_running_master_without_changing_its_listener() {
    let dirs = Dirs::new();
    let master = dirs.start_master("background-reused").await;
    let run = dirs
        .master(&["background", "--invite", "--timeout-ms", "5000"])
        .await;
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stdout.lines().count(), 1);
    assert!(run.stdout.starts_with("hn-code://pair?"), "{run:?}");
    assert!(master.terminate().await.success());
}

#[tokio::test(flavor = "multi_thread")]
async fn background_rejects_zero_timeout_without_starting_a_master() {
    let dirs = Dirs::new();
    let run = dirs.master(&["background", "--timeout-ms", "0"]).await;
    assert_eq!(run.code, 2, "{run:?}");
    assert!(run.stdout.is_empty(), "{run:?}");
    assert!(!dirs.data().join("admin.sock").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn background_reports_listener_failure_and_releases_the_directory() {
    let dirs = Dirs::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let run = dirs
        .master(&["background", "--listen", &address, "--timeout-ms", "5000"])
        .await;
    assert_eq!(run.code, 2, "{run:?}");
    assert!(run.stdout.is_empty(), "{run:?}");
    assert!(
        run.stderr.contains(address.rsplit(':').next().unwrap()),
        "{run:?}"
    );
    let offline = dirs.master(&["invite"]).await;
    assert_eq!(offline.code, 0, "{offline:?}");
    assert!(!dirs.data().join("admin.sock").exists());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn background_starts_persistent_loopback_master_and_keeps_pairing_secret_out_of_logs() {
    struct StopOnDrop(String);
    impl Drop for StopOnDrop {
        fn drop(&mut self) {
            if self.0.is_empty() {
                return;
            }
            let _status = std::process::Command::new("kill")
                .args(["-KILL", &self.0])
                .status();
        }
    }
    let dirs = Dirs::new();
    let mut command = tokio::process::Command::new(crate::common::MASTER_EXE);
    dirs.master_env(&mut command);
    let output = tokio::time::timeout(
        crate::common::RUN_BOUND,
        command
            .args(["background", "--invite", "--timeout-ms", "5000"])
            .env("NO_COLOR", "1")
            .kill_on_drop(true)
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    let log = std::fs::read_to_string(dirs.data().join("logs/master.log")).unwrap();
    let pid = log
        .split("pid=")
        .nth(1)
        .unwrap()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>();
    assert!(!pid.is_empty(), "{log}");
    let mut guard = StopOnDrop(pid);
    assert!(output.status.success(), "{output:?}");
    let uri = String::from_utf8(output.stdout).unwrap();
    assert_eq!(uri.lines().count(), 1);
    let endpoint = param(uri.trim(), "endpoint").unwrap();
    assert!(endpoint.starts_with("ws%3A%2F%2F127.0.0.1%3A"), "{uri}");
    assert!(!endpoint.ends_with("%3A0"), "{uri}");
    assert!(!log.contains(param(uri.trim(), "code").unwrap()));
    let reused = dirs
        .master(&["background", "--invite", "--timeout-ms", "5000"])
        .await;
    assert_eq!(reused.code, 0, "{reused:?}");
    assert_eq!(
        param(uri.trim(), "endpoint"),
        param(reused.stdout.trim(), "endpoint")
    );
    assert!(
        tokio::process::Command::new("kill")
            .args(["-TERM", &guard.0])
            .status()
            .await
            .unwrap()
            .success()
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while dirs.data().join("admin.sock").exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "background master did not stop"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    guard.0.clear();
}
