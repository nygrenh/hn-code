//! Database reset through the public process boundary.

use std::{fs, path::Path};

use master_runtime::DataDir;

use super::common::Dirs;

const DATABASE_FILES: [&str; 3] = ["master.db", "master.db-wal", "master.db-shm"];

fn seed(path: &Path) {
    fs::create_dir_all(path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(path.join("master.lock"), b"preserved lock inode").unwrap();
    for name in DATABASE_FILES {
        // Deliberately not a valid SQLite database: reset must never open it.
        fs::write(path.join(name), b"incompatible or corrupt database").unwrap();
    }
    fs::create_dir_all(path.join("keys")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path.join("keys"), fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::create_dir_all(path.join("sessions/retained/blobs")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path.join("sessions"), fs::Permissions::from_mode(0o700)).unwrap();
    }
    for name in [
        "keys/identity",
        "master.toml",
        "sessions/retained/session.db",
        "sessions/retained/blobs/content",
        "unrelated",
    ] {
        // Even invalid TOML and key material must not be read by reset.
        fs::write(path.join(name), b"retained bytes").unwrap();
    }
}

#[tokio::test]
async fn reset_corrupt_database_preserves_identity_sessions_and_lock_inode() {
    let dirs = Dirs::new();
    seed(&dirs.data());
    #[cfg(unix)]
    let inode = {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(dirs.data().join("master.lock")).unwrap().ino()
    };
    let result = dirs.master(&["--reset-db"]).await;
    assert_eq!(result.code, 0, "{result:?}");
    assert!(result.stdout.contains("identity keys"), "{result:?}");
    assert!(result.stdout.contains("no longer indexed"), "{result:?}");
    for name in DATABASE_FILES {
        assert!(!dirs.data().join(name).exists());
    }
    for name in [
        "keys/identity",
        "master.toml",
        "sessions/retained/session.db",
        "sessions/retained/blobs/content",
        "unrelated",
    ] {
        assert_eq!(fs::read(dirs.data().join(name)).unwrap(), b"retained bytes");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(
            fs::metadata(dirs.data().join("master.lock")).unwrap().ino(),
            inode
        );
    }
    let repeated = dirs.master(&["--reset-db"]).await;
    assert_eq!(repeated.code, 0, "{repeated:?}");
}

#[tokio::test]
async fn reset_missing_database_is_idempotent_without_creating_keys_or_database() {
    let dirs = Dirs::new();
    for _ in 0..2 {
        let result = dirs.master(&["--reset-db"]).await;
        assert_eq!(result.code, 0, "{result:?}");
        assert!(!dirs.data().join("keys").exists());
        assert!(!dirs.data().join("master.db").exists());
        assert!(!dirs.data().join("admin.sock").exists());
    }
}

#[tokio::test]
async fn reset_refuses_a_held_lifetime_lock() {
    let dirs = Dirs::new();
    seed(&dirs.data());
    let lock = DataDir::open(dirs.data()).unwrap();
    let result = dirs.master(&["--reset-db"]).await;
    assert_eq!(result.code, 3, "{result:?}");
    assert!(result.stderr.contains("stop it first"), "{result:?}");
    for name in DATABASE_FILES {
        assert!(dirs.data().join(name).exists());
    }
    drop(lock);
}

#[tokio::test]
async fn reset_flag_path_overrides_environment() {
    let dirs = Dirs::new();
    seed(&dirs.data());
    let other = dirs.path().join("other");
    seed(&other);
    let result = dirs
        .master(&["--reset-db", "--data-dir", other.to_str().unwrap()])
        .await;
    assert_eq!(result.code, 0, "{result:?}");
    for name in DATABASE_FILES {
        assert!(dirs.data().join(name).exists());
        assert!(!other.join(name).exists());
    }
}

#[tokio::test]
async fn reset_rejects_subcommands_and_server_options_before_deletion() {
    let dirs = Dirs::new();
    seed(&dirs.data());
    for args in [
        vec!["--reset-db", "serve"],
        vec!["--reset-db", "invite"],
        vec!["--reset-db", "background"],
        vec!["--reset-db", "devices", "list"],
        vec!["--reset-db", "--listen", "127.0.0.1:0"],
    ] {
        let result = dirs.master(&args).await;
        assert_eq!(result.code, 2, "{args:?}: {result:?}");
        assert!(dirs.data().join("master.db").exists());
    }
}

#[tokio::test]
async fn reset_preflights_all_targets_before_deleting() {
    let dirs = Dirs::new();
    seed(&dirs.data());
    fs::remove_file(dirs.data().join("master.db-shm")).unwrap();
    fs::create_dir(dirs.data().join("master.db-shm")).unwrap();
    let result = dirs.master(&["--reset-db"]).await;
    assert_eq!(result.code, 4, "{result:?}");
    assert!(dirs.data().join("master.db").exists());
    assert!(dirs.data().join("master.db-wal").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn reset_refuses_symlinks_including_dangling_sidecars() {
    use std::os::unix::fs::symlink;
    let dirs = Dirs::new();
    seed(&dirs.data());
    for name in DATABASE_FILES {
        let target = dirs.data().join(name);
        fs::remove_file(&target).unwrap();
        symlink(dirs.path().join("missing-target"), &target).unwrap();
        let result = dirs.master(&["--reset-db"]).await;
        assert_eq!(result.code, 4, "{name}: {result:?}");
        assert!(
            fs::symlink_metadata(&target)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        fs::remove_file(&target).unwrap();
        fs::write(target, b"database").unwrap();
    }
}

#[tokio::test]
async fn reset_uses_the_default_data_directory() {
    use super::common::{MASTER_EXE, run};
    let dirs = Dirs::new();
    let default = dirs.path().join("hn-code/master");
    seed(&default);
    let mut command = tokio::process::Command::new(MASTER_EXE);
    dirs.master_env(&mut command);
    command
        .env_remove("HN_CODE_DATA_DIR")
        .env("XDG_DATA_HOME", dirs.path())
        .env("LOCALAPPDATA", dirs.path())
        .arg("--reset-db");
    let result = run(command, "").await;
    assert_eq!(result.code, 0, "{result:?}");
    assert!(!default.join("master.db").exists());
    assert!(!dirs.data().exists());
}

#[cfg(unix)]
#[tokio::test]
async fn reset_refuses_a_running_master_without_removing_database() {
    let dirs = Dirs::new();
    let master = dirs.start_master("reset-lock-owner").await;
    let result = dirs.master(&["--reset-db"]).await;
    let retained = dirs.data().join("master.db").exists();
    let stopped = master.terminate().await;
    assert!(stopped.success(), "master did not stop cleanly: {stopped}");
    assert_eq!(result.code, 3, "{result:?}");
    assert!(retained);
}
