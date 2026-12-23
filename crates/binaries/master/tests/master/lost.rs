//! Masters whose data directory is moved, deleted or replaced while they run.

use std::{
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    time::{Duration, Instant},
};

use crate::common::{Dirs, MasterProcess};

const LOST: i32 = 5;
/// Bound of one filesystem wait.
const BOUND: Duration = Duration::from_secs(30);

/// Inode and contents of every file at the top of `directory`; a socket has no contents.
fn files(directory: &Path) -> BTreeMap<String, (u64, Vec<u8>)> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(directory).unwrap() {
        let entry = entry.unwrap();
        let metadata = entry.metadata().unwrap();
        if !metadata.is_dir() {
            let contents = fs::read(entry.path()).unwrap_or_default();
            let name = entry.file_name().into_string().unwrap();
            found.insert(name, (metadata.ino(), contents));
        }
    }
    found
}

/// The address file is the last thing a starting master writes.
async fn started(dirs: &Dirs, name: &str) -> MasterProcess {
    let master = dirs.start_master(name).await;
    let deadline = Instant::now() + BOUND;
    while fs::read(dirs.data().join("master.addr")).map_or(0, |text| text.len()) == 0 {
        assert!(Instant::now() < deadline, "no address: {}", dirs.logs());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    master
}

async fn assert_lost(dirs: &Dirs, master: MasterProcess) {
    let status = master.exited().await;
    let logs = dirs.logs();
    assert_eq!(status.code(), Some(LOST), "{logs}");
    assert!(logs.contains("stopping without touching it"), "{logs}");
    assert!(logs.contains("(data_dir_lost)"), "{logs}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_moved_directory_stops_the_master_and_stays_as_it_is() {
    let dirs = Dirs::new();
    let master = started(&dirs, "old").await;
    let moved = dirs.path().join("moved");
    fs::rename(dirs.data(), &moved).unwrap();
    fs::write(moved.join("stop.request"), b"").unwrap();
    assert_lost(&dirs, master).await;
    assert!(!dirs.data().exists(), "nothing is made at the old path");
    for name in ["stop.request", "admin.sock", "master.addr", "master.lock"] {
        assert!(moved.join(name).exists(), "{name} was removed");
    }

    // The moved directory is whole: a master runs on it again.
    fs::rename(&moved, dirs.data()).unwrap();
    fs::remove_file(dirs.data().join("admin.sock")).unwrap();
    let again = dirs.start_master("again").await;
    assert!(again.terminate().await.success(), "{}", dirs.logs());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_directory_stops_the_master() {
    let dirs = Dirs::new();
    let master = started(&dirs, "old").await;
    let deadline = Instant::now() + BOUND;
    // The master may still make a file while the directory is being emptied.
    while let Err(error) = fs::remove_dir_all(dirs.data()) {
        if error.kind() == ErrorKind::NotFound {
            break;
        }
        assert!(Instant::now() < deadline, "not deleted: {error}");
    }
    assert_lost(&dirs, master).await;
    assert!(!dirs.data().exists(), "nothing is made at the old path");
}

/// Runs an old master beside a new one that took its path, both paused, with a stop
/// request for the new one. `signal` reaches the old master as it wakes up.
async fn replaced(signal: Option<&str>) {
    let dirs = Dirs::new();
    let old = started(&dirs, "old").await;
    old.pause().await;
    fs::rename(dirs.data(), dirs.path().join("moved")).unwrap();
    let new = started(&dirs, "new").await;
    new.pause().await;
    fs::write(dirs.data().join("stop.request"), b"").unwrap();
    let before = files(&dirs.data());
    for name in ["master.db", "master.db-wal", "master.addr", "admin.sock"] {
        assert!(before.contains_key(name), "{name} is missing");
    }

    if let Some(signal) = signal {
        old.signal(signal).await;
    }
    old.signal("-CONT").await;
    if signal.is_some() {
        // It may finish its orderly stop before it looks at its directory.
        let code = old.exited().await.code();
        assert!(matches!(code, Some(0 | LOST)), "{code:?} {}", dirs.logs());
    } else {
        assert_lost(&dirs, old).await;
    }
    let after = files(&dirs.data());
    assert!(before == after, "the new master's files changed");

    new.signal("-CONT").await;
    let stopped = new.exited().await;
    assert!(stopped.success(), "its stop request: {}", dirs.logs());
    assert!(!dirs.data().join("admin.sock").exists());
    assert!(!dirs.data().join("master.addr").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_master_never_touches_the_directory_that_replaced_its_own() {
    replaced(None).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_orderly_stop_never_touches_the_directory_that_replaced_its_own() {
    replaced(Some("-TERM")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_directory_that_cannot_be_read_for_a_while_keeps_its_master() {
    let dirs = Dirs::new();
    let master = started(&dirs, "master").await;
    let mode = |mode| fs::set_permissions(dirs.data(), fs::Permissions::from_mode(mode)).unwrap();
    mode(0o000);
    let blocked = fs::read_dir(dirs.data()).is_err();
    let deadline = Instant::now() + BOUND;
    // Root reads it anyway.
    while blocked && !dirs.logs().contains("cannot be checked; still running") {
        assert!(Instant::now() < deadline, "not noticed: {}", dirs.logs());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    mode(0o700);
    let stopped = dirs.master(&["stop"]).await;
    assert_eq!(stopped.code, 0, "{stopped:?}");
    assert!(master.exited().await.success(), "{}", dirs.logs());
}
