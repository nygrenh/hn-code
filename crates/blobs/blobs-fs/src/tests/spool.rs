#![expect(
    unused_imports,
    reason = "the mandatory prelude import duplicates super::*"
)]
use crate::prelude::*;

use super::*;

fn key(byte: u8) -> SpoolKey {
    SpoolKey::from(ToolCallId::from_bytes([byte; 16]))
}

#[tokio::test]
async fn spool_appends_reads_tail_and_publishes_as_blob() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let spool = store.open_spool(key(1)).await.unwrap();
    assert_eq!(spool.append(b"hello ".to_vec()).await.unwrap(), 6);
    assert_eq!(spool.append(b"world".to_vec()).await.unwrap(), 11);
    assert_eq!(spool.tail(5).await.unwrap(), b"world");
    assert_eq!(spool.tail(100).await.unwrap(), b"hello world");
    assert!(!spool.truncated());
    let info = spool.into_blob().await.unwrap();
    assert_eq!(info.digest(), BlobDigest::of(b"hello world"));
    assert!(store.exists(info.digest()).await.unwrap());
    spool.discard().await.unwrap();
    spool.discard().await.unwrap();
    assert_eq!(spool.tail(1).await.unwrap_err().kind(), ErrorKind::NotFound);
}

#[tokio::test]
async fn duplicate_spool_handles_share_per_key_accounting() {
    let fixture = Fixture::new();
    let store = fixture.store_with(FsLimits::DEFAULT.with_max_spool_bytes(8));
    let first = store.open_spool(key(9)).await.unwrap();
    let second = store.open_spool(key(9)).await.unwrap();
    first.append(b"123456".to_vec()).await.unwrap();
    assert_eq!(second.append(b"7890".to_vec()).await.unwrap(), 8);
    assert!(second.truncated());
    assert_eq!(first.tail(100).await.unwrap(), b"12345678");
    first.discard().await.unwrap();
    let replacement = store.open_spool(key(9)).await.unwrap();
    replacement.append(b"fresh".to_vec()).await.unwrap();
    assert_eq!(replacement.tail(100).await.unwrap(), b"fresh");
}

#[tokio::test]
async fn spool_beyond_the_cap_is_truncated() {
    let fixture = Fixture::new();
    let store = fixture.store_with(FsLimits::DEFAULT.with_max_spool_bytes(8));
    let spool = store.open_spool(key(1)).await.unwrap();
    assert_eq!(spool.append(b"123456".to_vec()).await.unwrap(), 6);
    assert_eq!(spool.append(b"789abc".to_vec()).await.unwrap(), 8);
    assert!(spool.truncated());
    assert_eq!(spool.append(b"more".to_vec()).await.unwrap(), 8);
    assert_eq!(spool.tail(100).await.unwrap(), b"12345678");
    assert_eq!(spool.into_blob().await.unwrap().size(), 8);
}

#[tokio::test]
async fn leftover_spool_is_listed_and_reattached_after_a_crash() {
    let fixture = Fixture::new();
    {
        let spool = fixture.store().open_spool(key(5)).await.unwrap();
        spool.append(b"partial".to_vec()).await.unwrap();
    }
    let store = fixture.store();
    assert_eq!(store.spool_keys().await.unwrap(), [key(5)]);
    let spool = store.open_spool(key(5)).await.unwrap();
    assert_eq!(spool.written(), 7);
    assert_eq!(spool.tail(100).await.unwrap(), b"partial");
    spool.discard().await.unwrap();
    assert!(store.spool_keys().await.unwrap().is_empty());
}

#[tokio::test]
async fn foreign_files_in_logs_are_not_spool_keys() {
    let fixture = Fixture::new();
    let store = fixture.store();
    store.open_spool(key(1)).await.unwrap();
    let logs = fixture.session().join("logs");
    fs::write(logs.join("notes.txt"), b"x").unwrap();
    fs::write(logs.join(".out"), b"x").unwrap();
    fs::write(logs.join("NOT-A-UUID.out"), b"x").unwrap();
    assert_eq!(store.spool_keys().await.unwrap(), [key(1)]);
}

#[cfg(unix)]
#[tokio::test]
async fn symlinked_spool_file_is_rejected() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let logs = fixture.session().join("logs");
    fs::create_dir_all(&logs).unwrap();
    std::os::unix::fs::symlink(
        fixture.source("outside", b"secret"),
        logs.join(format!("{}.out", key(7))),
    )
    .unwrap();
    assert_eq!(
        store.open_spool(key(7)).await.unwrap_err().kind(),
        ErrorKind::Corrupt
    );
}

#[test]
fn spool_key_debug_and_display_are_non_empty_and_canonical() {
    let key = SpoolKey::from(ItemId::from_bytes([0xab; 16]));
    assert!(!format!("{key:?}").is_empty());
    assert_eq!(key.to_string(), "abababab-abab-abab-abab-abababababab");
}
