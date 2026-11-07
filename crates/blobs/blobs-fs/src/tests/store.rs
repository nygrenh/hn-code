#![expect(
    unused_imports,
    reason = "the mandatory prelude import duplicates super::*"
)]
use crate::prelude::*;

use super::*;

async fn put(store: &FileBlobStore, fixture: &Fixture, name: &str, bytes: &[u8]) -> BlobDigest {
    let source = fixture.source(name, bytes);
    store
        .put_file(source, PutExpect::up_to(1 << 20))
        .await
        .unwrap()
        .digest()
}

fn blob_file(fixture: &Fixture, digest: BlobDigest) -> PathBuf {
    let hex = digest.to_string();
    fixture
        .session()
        .join("blobs/sha256")
        .join(format!("{:02x}", digest.as_bytes()[0]))
        .join(hex)
}

fn tmp_entries(fixture: &Fixture) -> usize {
    fs::read_dir(fixture.session().join("blobs/tmp")).map_or(0, Iterator::count)
}

#[tokio::test]
async fn put_file_publishes_reads_back_and_is_idempotent() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let digest = put(&store, &fixture, "a", b"artifact").await;
    assert_eq!(digest, BlobDigest::of(b"artifact"));
    assert_eq!(put(&store, &fixture, "b", b"artifact").await, digest);
    assert!(store.exists(digest).await.unwrap());
    let range = store.open_range(digest, 8, 2, 4).await.unwrap();
    assert_eq!(range.bytes(), b"tifa");
    assert_eq!(range.total_size(), 8);
    assert_eq!(
        store.open_range(digest, 8, 6, 100).await.unwrap().bytes(),
        b"ct"
    );
    assert!(
        store
            .open_range(digest, 8, 8, 4)
            .await
            .unwrap()
            .bytes()
            .is_empty()
    );
    assert_eq!(tmp_entries(&fixture), 0);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(blob_file(&fixture, digest))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[tokio::test]
async fn put_file_with_wrong_digest_or_size_publishes_nothing() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let source = fixture.source("a", b"artifact");
    let wrong = BlobDigest::of(b"other");
    let error = store
        .put_file(source.clone(), PutExpect::up_to(100).with_digest(wrong))
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::DigestMismatch);
    let error = store
        .put_file(source, PutExpect::up_to(100).with_size(3))
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SizeMismatch);
    assert!(store.list().await.unwrap().is_empty());
    assert_eq!(tmp_entries(&fixture), 0);
}

#[tokio::test]
async fn put_file_over_size_cap_or_missing_or_directory_source_fails() {
    let fixture = Fixture::new();
    let store = fixture.store_with(FsLimits::DEFAULT.with_max_blob_bytes(4));
    let source = fixture.source("a", b"12345");
    assert_eq!(
        store
            .put_file(source.clone(), PutExpect::up_to(100))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::TooLarge
    );
    assert_eq!(
        store
            .put_file(source, PutExpect::up_to(2))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::TooLarge
    );
    assert_eq!(
        store
            .put_file(fixture.0.join("missing"), PutExpect::up_to(4))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        store
            .put_file(fixture.0.clone(), PutExpect::up_to(4))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidRequest
    );
    assert_eq!(tmp_entries(&fixture), 0);
}

#[tokio::test]
async fn put_file_over_session_quota_is_rejected_but_existing_content_is_not() {
    let fixture = Fixture::new();
    let store = fixture.store_with(FsLimits::DEFAULT.with_max_session_bytes(10));
    let first = put(&store, &fixture, "a", b"123456").await;
    let source = fixture.source("b", b"abcdef");
    let error = store
        .put_file(source, PutExpect::up_to(100))
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::QuotaExceeded);
    assert_eq!(put(&store, &fixture, "c", b"123456").await, first);
    assert_eq!(store.list().await.unwrap().len(), 1);
    assert_eq!(tmp_entries(&fixture), 0);
}

#[tokio::test]
async fn truncated_blob_file_is_corrupt_on_read() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let digest = put(&store, &fixture, "a", b"artifact").await;
    fs::OpenOptions::new()
        .write(true)
        .open(blob_file(&fixture, digest))
        .unwrap()
        .set_len(3)
        .unwrap();
    let error = store.open_range(digest, 8, 0, 8).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Corrupt);
}

#[tokio::test]
async fn missing_blob_is_not_found_and_bad_ranges_are_rejected() {
    let fixture = Fixture::new();
    let store = fixture.store_with(FsLimits::DEFAULT.with_max_chunk_bytes(4));
    let digest = put(&store, &fixture, "a", b"artifact").await;
    let missing = BlobDigest::of(b"missing");
    assert_eq!(
        store.open_range(missing, 3, 0, 1).await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert!(!store.exists(missing).await.unwrap());
    assert_eq!(
        store.open_range(digest, 8, 9, 1).await.unwrap_err().kind(),
        ErrorKind::InvalidRequest
    );
    assert_eq!(
        store.open_range(digest, 8, 0, 5).await.unwrap_err().kind(),
        ErrorKind::TooLarge
    );
}

#[cfg(unix)]
#[tokio::test]
async fn symlinked_blob_file_is_corrupt() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let digest = put(&store, &fixture, "a", b"artifact").await;
    let path = blob_file(&fixture, digest);
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(fixture.source("b", b"artifact"), &path).unwrap();
    assert_eq!(
        store.open_range(digest, 8, 0, 8).await.unwrap_err().kind(),
        ErrorKind::Corrupt
    );
}

#[tokio::test]
async fn corrupted_existing_blob_is_not_silently_reused_by_put() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let digest = put(&store, &fixture, "a", b"artifact").await;
    fs::write(blob_file(&fixture, digest), b"tampered").unwrap();
    let source = fixture.source("b", b"artifact");
    let error = store
        .put_file(source, PutExpect::up_to(100))
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Corrupt);
}

#[tokio::test]
async fn list_and_delete_cover_published_blobs_and_ignore_foreign_files() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let one = put(&store, &fixture, "a", b"one").await;
    let two = put(&store, &fixture, "b", b"two").await;
    fs::write(fixture.session().join("blobs/sha256/junk"), b"x").unwrap();
    fs::write(
        blob_file(&fixture, one).with_file_name("not-a-digest"),
        b"x",
    )
    .unwrap();
    let listed: HashSet<_> = store
        .list()
        .await
        .unwrap()
        .iter()
        .map(|e| e.info().digest())
        .collect();
    assert_eq!(listed, HashSet::from([one, two]));
    assert!(store.delete(one).await.unwrap());
    assert!(!store.delete(one).await.unwrap());
    assert!(!store.exists(one).await.unwrap());
    assert!(store.exists(two).await.unwrap());
}

#[tokio::test]
async fn concurrent_identical_puts_converge_without_leaking_temporaries() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let source = fixture.source("a", b"artifact");
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let store = store.clone();
        let source = source.clone();
        tasks.push(tokio::spawn(async move {
            store.put_file(source, PutExpect::up_to(100)).await
        }));
    }
    for task in tasks {
        assert_eq!(
            task.await.unwrap().unwrap().digest(),
            BlobDigest::of(b"artifact")
        );
    }
    assert_eq!(store.list().await.unwrap().len(), 1);
    assert_eq!(tmp_entries(&fixture), 0);
}

#[tokio::test]
async fn gc_removes_orphans_but_never_referenced_blobs() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let kept = put(&store, &fixture, "a", b"referenced").await;
    let orphan = put(&store, &fixture, "b", b"orphan").await;
    let request = GcRequest::new(in_set(kept), Duration::ZERO, Timestamp::MAX);
    let report = store.collect_garbage(request).await.unwrap();
    assert_eq!(report.removed(), [orphan]);
    assert_eq!(report.freed_bytes(), 6);
    assert!(store.exists(kept).await.unwrap());
    assert!(!store.exists(orphan).await.unwrap());
}

#[tokio::test]
async fn gc_keeps_blobs_younger_than_the_grace_period() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let young = put(&store, &fixture, "a", b"young").await;
    let request = GcRequest::new(HashSet::new(), Duration::from_secs(3600), now());
    assert!(
        store
            .collect_garbage(request)
            .await
            .unwrap()
            .removed()
            .is_empty()
    );
    assert!(store.exists(young).await.unwrap());
}

#[tokio::test]
async fn gc_keeps_a_reput_orphan_for_a_fresh_grace_period() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let digest = put(&store, &fixture, "a", b"orphan").await;
    let old = std::time::SystemTime::now() - Duration::from_secs(86_400);
    fs::OpenOptions::new()
        .write(true)
        .open(blob_file(&fixture, digest))
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert_eq!(put(&store, &fixture, "b", b"orphan").await, digest);
    let request = GcRequest::new(HashSet::new(), Duration::from_secs(3600), now());
    assert!(
        store
            .collect_garbage(request)
            .await
            .unwrap()
            .removed()
            .is_empty()
    );
    assert!(store.exists(digest).await.unwrap());
}

#[tokio::test]
async fn gc_never_removes_an_in_flight_blob() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let digest = put(&store, &fixture, "a", b"in flight").await;
    let guard = store.shared.mark_inflight(digest).unwrap();
    let report = store.collect_garbage(gc_everything()).await.unwrap();
    assert!(report.removed().is_empty());
    assert!(store.exists(digest).await.unwrap());
    drop(guard);
    let report = store.collect_garbage(gc_everything()).await.unwrap();
    assert_eq!(report.removed(), [digest]);
}

#[tokio::test]
async fn gc_never_removes_the_blob_of_a_completed_upload() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let stage = store.upload_stage();
    let bytes = b"staged content";
    let status = stage.begin(begin_request(bytes, 1, 1)).await.unwrap();
    stage
        .chunk(DEVICE, status.upload_id, 0, bytes.to_vec(), now())
        .await
        .unwrap();
    stage.finish(DEVICE, status.upload_id, now()).await.unwrap();
    let report = store.collect_garbage(gc_everything()).await.unwrap();
    assert!(report.removed().is_empty());
    assert!(store.exists(BlobDigest::of(bytes)).await.unwrap());
    stage.abort(DEVICE, status.upload_id).await.unwrap();
    assert_eq!(
        store
            .collect_garbage(gc_everything())
            .await
            .unwrap()
            .removed()
            .len(),
        1
    );
}

#[tokio::test]
async fn gc_removes_only_stale_temporaries() {
    let fixture = Fixture::new();
    let store = fixture.store();
    put(&store, &fixture, "a", b"x").await;
    let tmp = fixture.session().join("blobs/tmp");
    let stale = tmp.join("tmp-0-0");
    let fresh = tmp.join("tmp-0-1");
    fs::write(&stale, b"x").unwrap();
    fs::write(&fresh, b"x").unwrap();
    let old = std::time::SystemTime::now() - Duration::from_secs(86_400);
    fs::OpenOptions::new()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let request = GcRequest::new(in_set(BlobDigest::of(b"x")), Duration::ZERO, now());
    let report = store.collect_garbage(request).await.unwrap();
    assert_eq!(report.temporaries_removed(), 1);
    assert!(!stale.exists());
    assert!(fresh.exists());
}
