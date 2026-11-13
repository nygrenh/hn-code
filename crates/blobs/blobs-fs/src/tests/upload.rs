#![expect(
    unused_imports,
    reason = "the mandatory prelude import duplicates super::*"
)]
use crate::prelude::*;

use super::*;

fn upload_dir(fixture: &Fixture, id: UploadId) -> PathBuf {
    fixture.session().join("uploads").join(id.to_string())
}

async fn begin(stage: &FileUploadStage, bytes: &[u8], key: u8, upload: u8) -> UploadId {
    stage
        .begin(begin_request(bytes, key, upload))
        .await
        .unwrap()
        .upload_id
}

#[tokio::test]
async fn upload_round_trip_publishes_blob_and_marks_complete() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let stage = store.upload_stage();
    let bytes = b"hello upload";
    let id = begin(&stage, bytes, 1, 1).await;
    let status = stage
        .chunk(DEVICE, id, 0, bytes[..5].to_vec(), now())
        .await
        .unwrap();
    assert_eq!(status.received, 5);
    let status = stage
        .chunk(DEVICE, id, 5, bytes[5..].to_vec(), now())
        .await
        .unwrap();
    assert_eq!(status.received, bytes.len() as u64);
    let info = stage.finish(DEVICE, id, now()).await.unwrap();
    assert_eq!(info.digest(), BlobDigest::of(bytes));
    assert_eq!(info.size(), bytes.len() as u64);
    let status = stage.status(DEVICE, id).await.unwrap();
    assert_eq!(status.state, UploadState::Complete);
    assert_eq!(status.received, bytes.len() as u64);
    assert_eq!(stage.finish(DEVICE, id, now()).await.unwrap(), info);
    let read = store
        .open_range(info.digest(), info.size(), 0, 100)
        .await
        .unwrap();
    assert_eq!(read.bytes(), bytes);
    stage.abort(DEVICE, id).await.unwrap();
    assert!(!upload_dir(&fixture, id).exists());
}

#[tokio::test]
async fn chunk_at_the_wrong_offset_is_rejected_and_appends_nothing() {
    let fixture = Fixture::new();
    let stage = fixture.store().upload_stage();
    let bytes = b"0123456789";
    let id = begin(&stage, bytes, 1, 1).await;
    stage
        .chunk(DEVICE, id, 0, bytes[..4].to_vec(), now())
        .await
        .unwrap();
    for offset in [0_u64, 2, 6, 100] {
        let error = stage
            .chunk(DEVICE, id, offset, b"zz".to_vec(), now())
            .await
            .unwrap_err();
        assert_eq!(
            error.kind(),
            ErrorKind::OffsetMismatch { received: 4 },
            "offset {offset}"
        );
    }
    assert_eq!(stage.status(DEVICE, id).await.unwrap().received, 4);
}

#[tokio::test]
async fn resent_chunk_with_identical_bytes_is_acknowledged() {
    let fixture = Fixture::new();
    let stage = fixture.store().upload_stage();
    let bytes = b"0123456789";
    let id = begin(&stage, bytes, 1, 1).await;
    stage
        .chunk(DEVICE, id, 0, bytes[..6].to_vec(), now())
        .await
        .unwrap();
    let status = stage
        .chunk(DEVICE, id, 2, bytes[2..5].to_vec(), now())
        .await
        .unwrap();
    assert_eq!(status.received, 6);
    let error = stage
        .chunk(DEVICE, id, 2, b"xyz".to_vec(), now())
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::OffsetMismatch { received: 6 });
}

#[tokio::test]
async fn upload_resumes_after_reconnect_from_status_and_repeated_begin() {
    let fixture = Fixture::new();
    let bytes = b"resumable upload";
    let id = {
        let stage = fixture.store().upload_stage();
        let id = begin(&stage, bytes, 7, 1).await;
        stage
            .chunk(DEVICE, id, 0, bytes[..6].to_vec(), now())
            .await
            .unwrap();
        id
    };
    // A fresh store over the same directory models a restarted actor.
    let stage = fixture.store().upload_stage();
    assert_eq!(stage.status(DEVICE, id).await.unwrap().received, 6);
    let resumed = stage.begin(begin_request(bytes, 7, 9)).await.unwrap();
    assert_eq!(resumed.upload_id, id);
    assert_eq!(resumed.received, 6);
    stage
        .chunk(DEVICE, id, 6, bytes[6..].to_vec(), now())
        .await
        .unwrap();
    assert_eq!(
        stage.finish(DEVICE, id, now()).await.unwrap().digest(),
        BlobDigest::of(bytes)
    );
}

#[tokio::test]
async fn repeated_key_with_different_declaration_conflicts() {
    let fixture = Fixture::new();
    let stage = fixture.store().upload_stage();
    begin(&stage, b"aaaa", 1, 1).await;
    let error = stage.begin(begin_request(b"bbbb", 1, 2)).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
}

#[tokio::test]
async fn finish_with_wrong_digest_removes_staging() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let stage = store.upload_stage();
    let mut request = begin_request(b"expected", 1, 1);
    request.digest = BlobDigest::of(b"different");
    let id = stage.begin(request).await.unwrap().upload_id;
    stage
        .chunk(DEVICE, id, 0, b"expected".to_vec(), now())
        .await
        .unwrap();
    let error = stage.finish(DEVICE, id, now()).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::DigestMismatch);
    assert!(!upload_dir(&fixture, id).exists());
    assert_eq!(
        stage.status(DEVICE, id).await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert!(store.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn finish_with_data_longer_than_declared_removes_staging() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let stage = store.upload_stage();
    let id = begin(&stage, b"four", 1, 1).await;
    stage
        .chunk(DEVICE, id, 0, b"four".to_vec(), now())
        .await
        .unwrap();
    // Corrupt the staged data behind the stage's back.
    fs::write(upload_dir(&fixture, id).join("data"), b"four+extra").unwrap();
    let error = stage.finish(DEVICE, id, now()).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SizeMismatch);
    assert!(!upload_dir(&fixture, id).exists());
    assert!(store.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn finish_of_an_incomplete_upload_keeps_it_resumable() {
    let fixture = Fixture::new();
    let stage = fixture.store().upload_stage();
    let id = begin(&stage, b"abcdef", 1, 1).await;
    stage
        .chunk(DEVICE, id, 0, b"abc".to_vec(), now())
        .await
        .unwrap();
    let error = stage.finish(DEVICE, id, now()).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Incomplete);
    stage
        .chunk(DEVICE, id, 3, b"def".to_vec(), now())
        .await
        .unwrap();
    stage.finish(DEVICE, id, now()).await.unwrap();
}

#[tokio::test]
async fn chunk_past_declared_size_or_after_finish_is_rejected() {
    let fixture = Fixture::new();
    let stage = fixture.store().upload_stage();
    let id = begin(&stage, b"abc", 1, 1).await;
    let error = stage
        .chunk(DEVICE, id, 0, b"abcd".to_vec(), now())
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TooLarge);
    assert_eq!(
        stage
            .chunk(DEVICE, id, 0, Vec::new(), now())
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidRequest
    );
    stage
        .chunk(DEVICE, id, 0, b"abc".to_vec(), now())
        .await
        .unwrap();
    stage.finish(DEVICE, id, now()).await.unwrap();
    let error = stage
        .chunk(DEVICE, id, 3, b"d".to_vec(), now())
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
}

#[tokio::test]
async fn oversized_chunk_is_rejected() {
    let fixture = Fixture::new();
    let stage = fixture
        .store_with(FsLimits::DEFAULT.with_max_chunk_bytes(2))
        .upload_stage();
    let id = begin(&stage, b"abcd", 1, 1).await;
    let error = stage
        .chunk(DEVICE, id, 0, b"abc".to_vec(), now())
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TooLarge);
}

#[tokio::test]
async fn other_devices_cannot_see_or_touch_an_upload() {
    let fixture = Fixture::new();
    let stage = fixture.store().upload_stage();
    let id = begin(&stage, b"abc", 1, 1).await;
    assert_eq!(
        stage.status(OTHER_DEVICE, id).await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        stage
            .chunk(OTHER_DEVICE, id, 0, b"a".to_vec(), now())
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        stage
            .finish(OTHER_DEVICE, id, now())
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        stage.abort(OTHER_DEVICE, id).await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert!(upload_dir(&fixture, id).exists());
}

#[tokio::test]
async fn expired_staging_is_removed_and_fresh_staging_is_kept() {
    let fixture = Fixture::new();
    let stage = fixture.store().upload_stage();
    let mut old = begin_request(b"old", 1, 1);
    old.now = at(1_000);
    let old_id = stage.begin(old).await.unwrap().upload_id;
    let mut fresh = begin_request(b"fresh", 2, 2);
    fresh.now = at(3_500_000);
    let fresh_id = stage.begin(fresh).await.unwrap().upload_id;
    let removed = stage
        .expire(at(3_700_000), Duration::from_secs(3600))
        .await
        .unwrap();
    assert_eq!(removed, [old_id]);
    assert!(!upload_dir(&fixture, old_id).exists());
    assert_eq!(
        stage.status(DEVICE, old_id).await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    stage.status(DEVICE, fresh_id).await.unwrap();
}

#[tokio::test]
async fn last_chunk_time_extends_the_expiry_deadline() {
    let fixture = Fixture::new();
    let stage = fixture.store().upload_stage();
    let mut request = begin_request(b"abcd", 1, 1);
    request.now = at(0);
    let id = stage.begin(request).await.unwrap().upload_id;
    stage
        .chunk(DEVICE, id, 0, b"ab".to_vec(), at(3_000_000))
        .await
        .unwrap();
    assert!(
        stage
            .expire(at(3_700_000), Duration::from_secs(3600))
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        stage
            .expire(at(6_700_000), Duration::from_secs(3600))
            .await
            .unwrap(),
        [id]
    );
}

#[tokio::test]
async fn abort_propagates_corrupt_metadata() {
    let fixture = Fixture::new();
    let stage = fixture.store().upload_stage();
    let id = begin(&stage, b"abc", 1, 1).await;
    fs::write(upload_dir(&fixture, id).join("meta"), b"garbage").unwrap();
    assert_eq!(
        stage.abort(DEVICE, id).await.unwrap_err().kind(),
        ErrorKind::Corrupt
    );
    assert!(upload_dir(&fixture, id).exists());
}

#[cfg(unix)]
#[tokio::test]
async fn symlinked_upload_data_is_rejected_without_following_it() {
    let fixture = Fixture::new();
    let stage = fixture.store().upload_stage();
    let id = begin(&stage, b"abc", 1, 1).await;
    let outside = fixture.source("upload-outside", b"outside");
    fs::remove_file(upload_dir(&fixture, id).join("data")).unwrap();
    std::os::unix::fs::symlink(&outside, upload_dir(&fixture, id).join("data")).unwrap();
    assert_eq!(
        stage
            .chunk(DEVICE, id, 0, b"abc".to_vec(), now())
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::Corrupt
    );
    assert_eq!(fs::read(outside).unwrap(), b"outside");
}

#[tokio::test]
async fn concurrent_begins_reserve_quota_atomically() {
    let fixture = Fixture::new();
    let stage = fixture
        .store_with(FsLimits::DEFAULT.with_max_session_bytes(10))
        .upload_stage();
    let mut first = begin_request(&[1; 6], 1, 1);
    let mut second = begin_request(&[2; 6], 2, 2);
    first.now = at(1);
    second.now = at(2);
    let (left, right) = tokio::join!(stage.begin(first), stage.begin(second));
    assert_eq!(left.is_ok() as u8 + right.is_ok() as u8, 1);
    let error = left.err().or_else(|| right.err()).unwrap();
    assert_eq!(error.kind(), ErrorKind::QuotaExceeded);
}

#[tokio::test]
async fn unreadable_staging_is_expired_and_reported_as_corrupt() {
    let fixture = Fixture::new();
    let stage = fixture.store().upload_stage();
    let id = begin(&stage, b"abc", 1, 1).await;
    fs::write(upload_dir(&fixture, id).join("meta"), b"garbage").unwrap();
    assert_eq!(
        stage.status(DEVICE, id).await.unwrap_err().kind(),
        ErrorKind::Corrupt
    );
    assert!(stage.list().await.unwrap().is_empty());
    assert_eq!(
        stage
            .expire(now(), Duration::from_secs(3600))
            .await
            .unwrap(),
        [id]
    );
    assert!(!upload_dir(&fixture, id).exists());
}

#[tokio::test]
async fn begin_enforces_size_quota_and_staged_upload_limits() {
    let fixture = Fixture::new();
    let limits = FsLimits::DEFAULT
        .with_max_blob_bytes(8)
        .with_max_session_bytes(10)
        .with_max_staged_uploads(3, 2);
    let stage = fixture.store_with(limits).upload_stage();
    assert_eq!(
        stage
            .begin(begin_request(&[0; 9], 1, 1))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::TooLarge
    );
    assert_eq!(
        stage
            .begin(begin_request(&[], 1, 1))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidRequest
    );
    begin(&stage, &[1; 6], 1, 1).await;
    // 6 declared + 6 more exceeds the 10-byte session quota.
    assert_eq!(
        stage
            .begin(begin_request(&[2; 6], 2, 2))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::QuotaExceeded
    );
    begin(&stage, &[3; 2], 3, 3).await;
    // The owner already has two staged uploads.
    assert_eq!(
        stage
            .begin(begin_request(&[4; 1], 4, 4))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::Busy
    );
    assert_eq!(stage.list().await.unwrap().len(), 2);
}

#[tokio::test]
async fn staged_upload_cap_per_session_is_enforced_across_devices() {
    let fixture = Fixture::new();
    let stage = fixture
        .store_with(FsLimits::DEFAULT.with_max_staged_uploads(1, 1))
        .upload_stage();
    begin(&stage, b"a", 1, 1).await;
    let mut request = begin_request(b"b", 2, 2);
    request.owner = OTHER_DEVICE;
    assert_eq!(
        stage.begin(request).await.unwrap_err().kind(),
        ErrorKind::Busy
    );
}
