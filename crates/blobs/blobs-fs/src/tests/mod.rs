use crate::prelude::*;

use std::{
    collections::HashSet,
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use blobs::{
    BeginUpload, BlobDigest, BlobStore, GcRequest, MediaType, PutExpect, UploadStage, UploadState,
};
use id_base::{DeviceId, IdempotencyKey, ItemId, ToolCallId, UploadId};
use runtime_base::{BlockingPool, BlockingPoolLimits};
use time_base::Timestamp;

mod spool;
mod store;
mod upload;

static NEXT: AtomicU64 = AtomicU64::new(0);

/// Temporary directory removed on drop. `session/` is the store root.
struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "hn-code-blobs-fs-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn session(&self) -> PathBuf {
        self.0.join("session")
    }
    fn store_with(&self, limits: FsLimits) -> FileBlobStore {
        FileBlobStore::new(
            self.session(),
            BlockingPool::new(BlockingPoolLimits::DEFAULT),
            limits,
        )
        .unwrap()
    }
    fn store(&self) -> FileBlobStore {
        self.store_with(FsLimits::DEFAULT)
    }
    fn source(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(format!("src-{name}"));
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

fn now() -> Timestamp {
    Timestamp::now().unwrap()
}

fn at(millis: i64) -> Timestamp {
    Timestamp::from_unix_millis(millis).unwrap()
}

const DEVICE: DeviceId = DeviceId::from_bytes([1; 32]);
const OTHER_DEVICE: DeviceId = DeviceId::from_bytes([2; 32]);

fn begin_request(bytes: &[u8], key: u8, upload: u8) -> BeginUpload {
    BeginUpload {
        owner: DEVICE,
        key: IdempotencyKey::from_bytes([key; 16]),
        upload_id: UploadId::from_bytes([upload; 16]),
        size: bytes.len() as u64,
        digest: BlobDigest::of(bytes),
        media_type: MediaType::OctetStream,
        now: now(),
    }
}

#[test]
fn relative_session_dir_is_rejected() {
    let pool = BlockingPool::new(BlockingPoolLimits::DEFAULT);
    let error = FileBlobStore::new("relative/dir", pool, FsLimits::DEFAULT).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRoot);
}

#[test]
fn debug_output_is_non_empty() {
    let fixture = Fixture::new();
    let store = fixture.store();
    assert!(!format!("{store:?}").is_empty());
    assert!(!format!("{:?}", store.upload_stage()).is_empty());
    assert!(!format!("{:?}", FsLimits::DEFAULT).is_empty());
    assert!(!format!("{:?}", SpoolKey::from(ToolCallId::from_bytes([3; 16]))).is_empty());
}

#[test]
fn paths_are_derived_only_from_typed_ids_and_stay_under_root() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let layout = &store.shared.layout;
    let root = fixture.session();
    for byte in [0_u8, 0x7f, 0xff] {
        let digest = BlobDigest::from_bytes([byte; 32]);
        let blob = layout.blob_path(digest);
        let relative = blob.strip_prefix(&root).unwrap();
        let parts: Vec<_> = relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            parts,
            [
                "blobs",
                "sha256",
                &format!("{byte:02x}"),
                &digest.to_string()
            ]
        );
        let upload = layout.upload_dir(UploadId::from_bytes([byte; 16]));
        assert!(upload.starts_with(root.join("uploads")));
        assert_eq!(upload.strip_prefix(&root).unwrap().components().count(), 2);
        let spool = layout.spool_path(SpoolKey::from(ItemId::from_bytes([byte; 16])));
        assert!(spool.starts_with(root.join("logs")));
        assert_eq!(spool.strip_prefix(&root).unwrap().components().count(), 2);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn symlinked_session_subdirectory_is_rejected() {
    let fixture = Fixture::new();
    let outside = fixture.0.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(fixture.session()).unwrap();
    std::os::unix::fs::symlink(&outside, fixture.session().join("blobs")).unwrap();
    let source = fixture.source("a", b"data");
    let error = fixture
        .store()
        .put_file(source, PutExpect::up_to(100))
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRoot);
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}

fn in_set(digest: BlobDigest) -> HashSet<BlobDigest> {
    HashSet::from([digest])
}

fn gc_everything() -> GcRequest {
    GcRequest::new(HashSet::new(), Duration::ZERO, Timestamp::MAX)
}
