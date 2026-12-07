//! The reset maintenance path works headlessly, before window or key-store setup.
#![expect(
    clippy::unwrap_used,
    reason = "test fixtures assert their setup invariants by panicking"
)]

use std::fs;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::Duration;

use client_cache_sqlite::SqliteClientCache;

async fn run(root: &Path, args: &[&str]) -> Output {
    let child = tokio::process::Command::new(env!("CARGO_BIN_EXE_hn-code-gui"))
        .args(args)
        .env("HN_CODE_CONFIG_DIR", root.join("config"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("HN_CODE_LOG_FILE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(30), child.wait_with_output())
        .await
        .expect("headless reset exited in time")
        .unwrap()
}

#[tokio::test]
async fn reset_removes_incompatible_database_without_opening_window_or_keys() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("config");
    fs::create_dir_all(&dir).unwrap();
    for name in [
        "client.db",
        "client.db-wal",
        "client.db-shm",
        "keys",
        "gui-state.json",
    ] {
        fs::write(dir.join(name), b"incompatible fixture").unwrap();
    }
    let output = run(root.path(), &["--reset-db"]).await;
    assert!(output.status.success(), "{output:?}");
    for name in ["client.db", "client.db-wal", "client.db-shm"] {
        assert!(!dir.join(name).exists(), "{name} survived reset");
    }
    for name in ["keys", "gui-state.json"] {
        assert_eq!(fs::read(dir.join(name)).unwrap(), b"incompatible fixture");
    }
    assert!(run(root.path(), &["--reset-db"]).await.status.success());
}

#[tokio::test]
async fn explicit_config_dir_wins_and_missing_reset_is_idempotent() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("custom");
    let args = ["--reset-db", "--config-dir", dir.to_str().unwrap()];
    for _ in 0..2 {
        let output = run(root.path(), &args).await;
        assert!(output.status.success(), "{output:?}");
    }
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("client.db"), b"incompatible").unwrap();
    let other = root.path().join("config");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("client.db"), b"preserved").unwrap();
    let output = run(root.path(), &args).await;
    assert!(output.status.success(), "{output:?}");
    assert!(!dir.join("client.db").exists());
    assert_eq!(fs::read(other.join("client.db")).unwrap(), b"preserved");
}

#[tokio::test]
async fn reset_refuses_open_database_and_demo_without_deleting() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("config");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("client.db");
    let cache = SqliteClientCache::open(&path).unwrap();
    let output = run(root.path(), &["--reset-db"]).await;
    assert!(!output.status.success(), "{output:?}");
    assert!(path.exists());
    cache.close().unwrap();
    let before = fs::read(&path).unwrap();
    let output = run(root.path(), &["--reset-db", "--demo"]).await;
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert_eq!(fs::read(path).unwrap(), before);
}
