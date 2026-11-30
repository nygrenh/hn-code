//! Reset is a one-shot filesystem operation, even for an incompatible database.

use std::fs;

use client_cache_sqlite::SqliteClientCache;

use crate::common::Env;

#[tokio::test]
async fn reset_removes_incompatible_database_and_sidecars_preserving_other_files() {
    let env = Env::new();
    let dir = env.config_dir();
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
    let run = env.run(&["--reset-db"], "").await;
    assert_eq!(run.code, 0, "{run:?}");
    for name in ["client.db", "client.db-wal", "client.db-shm"] {
        assert!(!dir.join(name).exists(), "{name} survived reset");
    }
    for name in ["keys", "gui-state.json"] {
        assert_eq!(fs::read(dir.join(name)).unwrap(), b"incompatible fixture");
    }
    assert_eq!(env.run(&["--reset-db"], "").await.code, 0);
}

#[tokio::test]
async fn explicit_config_dir_overrides_environment_and_missing_reset_is_idempotent() {
    let env = Env::new();
    let dir = env.path().join("custom");
    let path = dir.to_str().unwrap();
    for _ in 0..2 {
        let run = env.run(&["--config-dir", path, "--reset-db"], "").await;
        assert_eq!(run.code, 0, "{run:?}");
    }
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("client.db"), b"incompatible").unwrap();
    fs::create_dir_all(env.config_dir()).unwrap();
    fs::write(env.config_dir().join("client.db"), b"preserved").unwrap();
    let run = env.run(&["--reset-db", "--config-dir", path], "").await;
    assert_eq!(run.code, 0, "{run:?}");
    assert!(!dir.join("client.db").exists());
    assert_eq!(
        fs::read(env.config_dir().join("client.db")).unwrap(),
        b"preserved"
    );
}

#[tokio::test]
async fn reset_refuses_an_open_client_database_and_subcommands() {
    let env = Env::new();
    fs::create_dir_all(env.config_dir()).unwrap();
    let path = env.config_dir().join("client.db");
    let cache = SqliteClientCache::open(&path).unwrap();
    let run = env.run(&["--json", "--reset-db"], "").await;
    assert_ne!(run.code, 0, "{run:?}");
    let error: serde_json::Value = serde_json::from_str(run.stderr.trim()).unwrap();
    assert_eq!(error["error"]["kind"], "local_store");
    assert!(path.exists());
    cache.close().unwrap();
    let before = fs::read(&path).unwrap();
    let run = env.run(&["--reset-db", "masters", "ls"], "").await;
    assert_eq!(run.code, 2, "{run:?}");
    assert_eq!(fs::read(path).unwrap(), before);
}

#[tokio::test]
async fn reset_says_what_it_removed_and_where() {
    let env = Env::new();
    let dir = env.config_dir();
    let none = env.run(&["--reset-db"], "").await;
    assert!(none.stdout.contains("nothing to reset"), "{none:?}");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("client.db"), b"incompatible").unwrap();
    let run = env.run(&["--reset-db"], "").await;
    assert_eq!(run.code, 0, "{run:?}");
    let db = dir.join("client.db");
    assert!(run.stdout.contains("client database reset"), "{run:?}");
    assert!(run.stdout.contains(db.to_str().unwrap()), "{run:?}");
    assert!(run.stdout.contains("device keys kept"), "{run:?}");
    fs::write(&db, b"incompatible").unwrap();
    let json = env.run(&["--json", "--reset-db"], "").await.json();
    assert_eq!(json["reset"], true);
    assert_eq!(json["database"], db.to_str().unwrap());
    assert!(json["keys_kept"].as_str().unwrap().ends_with("keys"));
}
