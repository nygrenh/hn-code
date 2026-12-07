//! Explicit resets never open SQLite and preserve the shared lock identity.
use std::fs;
use std::time::{Duration, Instant};

use client_state::ClientRegistry;
use hn_code_client_cache_sqlite::{ErrorKind, OpenOutcome, SqliteClientCache};
use tempfile::TempDir;

use crate::schema::{add_unknown_migration, populated};
use crate::support::Fixture;

#[test]
fn active_handles_refuse_reset_without_waiting_or_changing_data() {
    let fixture = Fixture::new();
    fixture.master(1);
    let second = fixture.second();
    let before = fs::read(&fixture.path).expect("read before");
    let started = Instant::now();
    let error = SqliteClientCache::reset(&fixture.path).expect_err("active handles");
    assert_eq!(error.kind(), ErrorKind::Busy);
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(fs::read(&fixture.path).expect("read after"), before);
    assert_eq!(fixture.cache.masters().expect("masters").len(), 1);
    fixture.cache.close().expect("close first");
    assert_eq!(
        SqliteClientCache::reset(&fixture.path)
            .expect_err("second handle")
            .kind(),
        ErrorKind::Busy
    );
    second.close().expect("close second");
    SqliteClientCache::reset(&fixture.path).expect("reset closed handles");
    assert!(!fixture.path.exists());
}

#[test]
fn missing_files_and_parents_succeed_idempotently() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("missing").join("client.db");
    SqliteClientCache::reset(&path).expect("missing parent");
    assert!(!dir.path().join("missing").exists());
    let path = dir.path().join("client.db");
    SqliteClientCache::reset(&path).expect("missing db");
    SqliteClientCache::reset(&path).expect("repeat");
    assert!(!path.exists());
    assert!(dir.path().join("client.db.lock").is_file());
    fs::write(dir.path().join("client.db-wal"), b"orphan wal").expect("orphan wal");
    fs::write(dir.path().join("client.db-shm"), b"orphan shm").expect("orphan shm");
    SqliteClientCache::reset(&path).expect("orphan sidecars");
    assert!(!dir.path().join("client.db-wal").exists());
    assert!(!dir.path().join("client.db-shm").exists());
}

#[test]
fn parent_traversal_is_rejected_before_creating_a_lock() {
    let dir = TempDir::new().expect("temp dir");
    let child = dir.path().join("child");
    fs::create_dir(&child).expect("child dir");
    let path = child.join("..").join("client.db");
    fs::write(dir.path().join("client.db"), b"preserve").expect("database");
    let error = SqliteClientCache::reset(&path).expect_err("parent traversal");
    assert_eq!(error.kind(), ErrorKind::Invalid { field: "path" });
    assert_eq!(
        fs::read(dir.path().join("client.db")).expect("preserved"),
        b"preserve"
    );
    assert!(!dir.path().join("client.db.lock").exists());
}

#[test]
fn corrupt_database_and_sidecars_are_removed_without_touching_other_files() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("client.db");
    for name in ["client.db", "client.db-wal", "client.db-shm"] {
        fs::write(dir.path().join(name), b"not sqlite").expect("write corrupt file");
    }
    for name in ["keys", "other.db", "client.db.rebuild", "client.db.lock"] {
        fs::write(dir.path().join(name), b"preserve").expect("write unrelated file");
    }
    #[cfg(unix)]
    let lock_inode = {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(dir.path().join("client.db.lock"))
            .expect("lock metadata")
            .ino()
    };
    SqliteClientCache::reset(&path).expect("reset corrupt db");
    for name in ["client.db", "client.db-wal", "client.db-shm"] {
        assert!(!dir.path().join(name).exists());
    }
    for name in ["keys", "other.db", "client.db.rebuild", "client.db.lock"] {
        assert_eq!(
            fs::read(dir.path().join(name)).expect("preserved"),
            b"preserve"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(
            fs::metadata(dir.path().join("client.db.lock"))
                .expect("lock metadata")
                .ino(),
            lock_inode
        );
    }
    let reopened = SqliteClientCache::open(&path).expect("fresh open");
    assert_eq!(reopened.outcome(), OpenOutcome::Opened);
    assert!(reopened.masters().expect("empty registry").is_empty());
    reopened.close().expect("close");
}

#[test]
fn incompatible_schema_is_removed_without_salvaging_registry() {
    let fixture = populated();
    add_unknown_migration(&fixture);
    fixture.cache.close().expect("close");
    SqliteClientCache::reset(&fixture.path).expect("reset incompatible schema");
    let reopened = SqliteClientCache::open(&fixture.path).expect("fresh open");
    assert_eq!(reopened.outcome(), OpenOutcome::Opened);
    assert!(reopened.masters().expect("registry").is_empty());
    reopened.close().expect("close");
}

#[test]
fn directory_targets_are_rejected_before_any_file_is_removed() {
    for unsafe_name in [
        "client.db",
        "client.db-wal",
        "client.db-shm",
        "client.db.lock",
    ] {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join("client.db");
        fs::create_dir(dir.path().join(unsafe_name)).expect("directory target");
        for name in [
            "client.db",
            "client.db-wal",
            "client.db-shm",
            "client.db.lock",
        ] {
            if name != unsafe_name {
                fs::write(dir.path().join(name), b"preserve").expect("file");
            }
        }
        let error = SqliteClientCache::reset(&path).expect_err("unsafe directory");
        assert_eq!(error.kind(), ErrorKind::Invalid { field: "path" });
        for name in [
            "client.db",
            "client.db-wal",
            "client.db-shm",
            "client.db.lock",
        ] {
            if name != unsafe_name {
                assert_eq!(
                    fs::read(dir.path().join(name)).expect("preserved"),
                    b"preserve"
                );
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn symlink_targets_and_ancestors_are_rejected_without_following_them() {
    use std::os::unix::fs::symlink;

    for unsafe_name in [
        "client.db",
        "client.db-wal",
        "client.db-shm",
        "client.db.lock",
    ] {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join("client.db");
        let target = dir.path().join("keys");
        fs::write(&target, b"secret").expect("keys");
        symlink(&target, dir.path().join(unsafe_name)).expect("symlink");
        if unsafe_name != "client.db" {
            fs::write(&path, b"database").expect("database");
        }
        let error = SqliteClientCache::reset(&path).expect_err("unsafe symlink");
        assert_eq!(error.kind(), ErrorKind::Invalid { field: "path" });
        assert_eq!(fs::read(&target).expect("keys preserved"), b"secret");
        assert!(
            fs::symlink_metadata(dir.path().join(unsafe_name))
                .expect("link")
                .file_type()
                .is_symlink()
        );
        if unsafe_name != "client.db" {
            assert_eq!(fs::read(&path).expect("database preserved"), b"database");
        }
    }
    let dir = TempDir::new().expect("temp dir");
    let target = dir.path().join("target");
    fs::create_dir(&target).expect("target dir");
    fs::write(target.join("client.db"), b"database").expect("database");
    let alias = dir.path().join("alias");
    symlink(&target, &alias).expect("ancestor symlink");
    let error = SqliteClientCache::reset(&alias.join("client.db")).expect_err("ancestor");
    assert_eq!(error.kind(), ErrorKind::Invalid { field: "path" });
    assert_eq!(
        fs::read(target.join("client.db")).expect("preserved"),
        b"database"
    );
    assert!(!target.join("client.db.lock").exists());
    let dangling = dir.path().join("dangling.db");
    symlink(dir.path().join("missing"), &dangling).expect("dangling symlink");
    let error = SqliteClientCache::reset(&dangling).expect_err("dangling symlink target");
    assert_eq!(error.kind(), ErrorKind::Invalid { field: "path" });
    assert!(
        fs::symlink_metadata(&dangling)
            .expect("dangling link preserved")
            .file_type()
            .is_symlink()
    );
}
