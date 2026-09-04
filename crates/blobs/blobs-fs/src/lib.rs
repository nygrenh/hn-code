//! Private filesystem adapter for content-addressed blobs.
#![forbid(unsafe_code)]

use base::BoxFuture;
use blobs::{Blob, BlobDigest, BlobStore};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

error_base::define_error!(
    Error,
    ErrorKind,
    blobs_fs_err {
        InvalidRoot,
        TooLarge,
        InvalidData,
        Io,
        Internal
    }
);

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
static FAIL_BLOB_PUBLICATION: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[derive(Clone, Debug)]
/// Content-addressed filesystem store with private Unix permissions.
pub struct FileBlobStore {
    root: PathBuf,
}

impl FileBlobStore {
    /// Creates an adapter rooted at an absolute path.
    ///
    /// The caller must provide a trusted parent directory. The adapter rejects
    /// a root or blob path observed as a symlink, but portable path APIs cannot
    /// make the check-and-open sequence race-free against an attacker that can
    /// replace the root or its parent concurrently.
    ///
    /// # Errors
    /// Returns [`ErrorKind::InvalidRoot`] when `root` is not absolute. The constructor performs no
    /// I/O; directories are created on first publication.
    ///
    /// # Panics
    /// This operation does not panic for arbitrary platform paths.
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, Error> {
        let root = root.into();
        if !root.is_absolute() {
            return Err(blobs_fs_err!(InvalidRoot, "blob root must be absolute"));
        }
        Ok(Self { root })
    }
    fn path(&self, digest: BlobDigest) -> PathBuf {
        self.root.join(digest.to_string())
    }
}

impl BlobStore for FileBlobStore {
    type Error = Error;
    fn put<'a>(&'a self, blob: Blob) -> BoxFuture<'a, Result<BlobDigest, Error>> {
        Box::pin(async move {
            ensure_private_root(&self.root).await?;
            let digest = blob.digest();
            let destination = self.path(digest);
            if tokio::fs::try_exists(&destination)
                .await
                .map_err(io_error)?
            {
                let existing = self.get(digest, blob.bytes().len()).await?;
                return match existing {
                    Some(existing) if existing.bytes() == blob.bytes() => Ok(digest),
                    _ => Err(blobs_fs_err!(
                        InvalidData,
                        "existing blob does not match its identity"
                    )),
                };
            }
            let (temporary, mut file) = create_temporary(&self.root).await?;
            // `create_new` makes this path exclusively ours. Always remove it
            // after the attempt, including a concurrent publication race or a
            // failed write/sync, without ever touching another writer's file.
            let publication = async {
                file.write_all(blob.bytes()).await.map_err(io_error)?;
                file.sync_all().await.map_err(io_error)?;
                drop(file);
                #[cfg(test)]
                if FAIL_BLOB_PUBLICATION.swap(false, Ordering::SeqCst) {
                    return Err(blobs_fs_err!(Io, "injected blob publication failure"));
                }
                match tokio::fs::hard_link(&temporary, &destination).await {
                    Ok(()) => {
                        // The linked directory entry must reach stable storage before an
                        // execution event can safely refer to this digest.
                        sync_directory(&self.root).await?;
                        Ok(digest)
                    }
                    Err(_error) if tokio::fs::try_exists(&destination).await.unwrap_or(false) => {
                        let existing = self.get(digest, blob.bytes().len()).await?;
                        match existing {
                            Some(existing) if existing.bytes() == blob.bytes() => Ok(digest),
                            _ => Err(blobs_fs_err!(
                                InvalidData,
                                "existing blob does not match its identity"
                            )),
                        }
                    }
                    Err(error) => Err(blobs_fs_err!(Io, "blob publication failed", error,)),
                }
            }
            .await;
            let cleanup = remove_owned_temporary(&temporary, &self.root).await;
            match publication {
                Ok(digest) => {
                    cleanup?;
                    Ok(digest)
                }
                Err(error) => match cleanup {
                    Ok(()) => Err(error),
                    Err(cleanup_error) => Err(cleanup_error),
                },
            }
        })
    }
    fn get<'a>(
        &'a self,
        digest: BlobDigest,
        max_size: usize,
    ) -> BoxFuture<'a, Result<Option<Blob>, Error>> {
        Box::pin(async move {
            validate_existing_root(&self.root).await?;
            let path = self.path(digest);
            let metadata = match tokio::fs::symlink_metadata(&path).await {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(io_error(error)),
            };
            if !metadata.file_type().is_file() {
                return Err(blobs_fs_err!(
                    InvalidData,
                    "stored blob is not a regular file"
                ));
            }
            let file = match tokio::fs::File::open(&path).await {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(io_error(error)),
            };
            let limit = u64::try_from(max_size).map_err(|error| {
                blobs_fs_err!(TooLarge, "blob size limit is unsupported", error,)
            })?;
            if metadata.len() > limit {
                return Err(blobs_fs_err!(TooLarge, "stored blob exceeds size limit"));
            }
            let mut bytes = Vec::with_capacity(max_size.min(metadata.len() as usize));
            file.take(limit.saturating_add(1))
                .read_to_end(&mut bytes)
                .await
                .map_err(io_error)?;
            if bytes.len() > max_size {
                return Err(blobs_fs_err!(TooLarge, "stored blob exceeds size limit"));
            }
            let blob = Blob::new(bytes, max_size)
                .map_err(|error| blobs_fs_err!(InvalidData, "stored blob is invalid", error,))?;
            if blob.digest() != digest {
                return Err(blobs_fs_err!(
                    InvalidData,
                    "stored blob digest does not match its identity"
                ));
            }
            Ok(Some(blob))
        })
    }
}

async fn ensure_private_root(root: &Path) -> Result<(), Error> {
    create_missing_root_directories(root).await?;
    validate_root_metadata(root).await?;
    #[cfg(unix)]
    tokio::fs::set_permissions(
        root,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
    )
    .await
    .map_err(io_error)?;
    // Persist the root's permissions and, when it was newly created, its
    // directory metadata after the parent-entry sync below.
    sync_directory(root).await
}

/// Creates missing root components one at a time. Each successful creation is
/// followed by syncing its parent, so returning from first publication never
/// acknowledges a root entry that has not reached stable storage on Unix.
async fn create_missing_root_directories(root: &Path) -> Result<(), Error> {
    let mut missing = Vec::new();
    let mut current = root;
    loop {
        match tokio::fs::symlink_metadata(current).await {
            Ok(metadata) => {
                validate_root_file_type(&metadata)?;
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.push(current.to_path_buf());
                current = current
                    .parent()
                    .ok_or_else(|| blobs_fs_err!(InvalidRoot, "blob root has no parent"))?;
            }
            Err(error) => return Err(io_error(error)),
        }
    }
    for directory in missing.iter().rev() {
        match tokio::fs::create_dir(directory).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                validate_root_metadata(directory).await?;
            }
            Err(error) => return Err(io_error(error)),
        }
        let parent = directory
            .parent()
            .ok_or_else(|| blobs_fs_err!(InvalidRoot, "blob root has no parent"))?;
        sync_directory(parent).await?;
    }
    Ok(())
}

async fn validate_existing_root(root: &Path) -> Result<(), Error> {
    match tokio::fs::symlink_metadata(root).await {
        Ok(metadata) => validate_root_file_type(&metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(error)),
    }
}

async fn validate_root_metadata(root: &Path) -> Result<(), Error> {
    let metadata = tokio::fs::symlink_metadata(root).await.map_err(io_error)?;
    validate_root_file_type(&metadata)
}

fn validate_root_file_type(metadata: &std::fs::Metadata) -> Result<(), Error> {
    if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
        return Err(blobs_fs_err!(InvalidRoot, "blob root is not a directory"));
    }
    Ok(())
}

#[cfg(unix)]
async fn sync_directory(path: &Path) -> Result<(), Error> {
    tokio::fs::File::open(path)
        .await
        .map_err(io_error)?
        .sync_all()
        .await
        .map_err(io_error)
}

#[cfg(not(unix))]
async fn sync_directory(_path: &Path) -> Result<(), Error> {
    // Windows does not expose a portable directory fsync through std/Tokio.
    Ok(())
}

/// Removes the temporary allocated by this invocation and persists its removal.
/// The caller only passes a path returned by `create_temporary`, which uses
/// `create_new`; it therefore cannot delete a concurrent writer's temporary.
async fn remove_owned_temporary(temporary: &Path, root: &Path) -> Result<(), Error> {
    match tokio::fs::remove_file(temporary).await {
        Ok(()) => sync_directory(root).await,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(error)),
    }
}

async fn create_temporary(root: &Path) -> Result<(PathBuf, tokio::fs::File), Error> {
    for _attempt in 0..32 {
        let suffix = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = root.join(format!(".tmp-{}-{suffix}", std::process::id()));
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            options.mode(0o600);
        }
        match options.open(&path).await {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_error(error)),
        }
    }
    Err(blobs_fs_err!(
        Io,
        "unable to allocate a private temporary blob"
    ))
}

fn io_error(error: std::io::Error) -> Error {
    blobs_fs_err!(Io, "blob filesystem operation failed", error,)
}

fn _assert_send_sync<T: Send + Sync>() {}
const _: fn() = _assert_send_sync::<FileBlobStore>;

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!(
                "tau-blob-test-{}-{}",
                std::process::id(),
                TEST_COUNTER.fetch_add(1, Ordering::Relaxed)
            )))
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _cleanup = std::fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn atomically_round_trips_and_reuses_identity() {
        let fixture = Fixture::new();
        let store = FileBlobStore::new(&fixture.0).expect("absolute fixture");
        let blob = Blob::new(b"artifact".to_vec(), 8).expect("bounded fixture");
        let digest = store.put(blob.clone()).await.expect("first publish");
        assert_eq!(store.put(blob).await.expect("idempotent publish"), digest);
        assert_eq!(
            store
                .get(digest, 8)
                .await
                .expect("read")
                .expect("present")
                .bytes(),
            b"artifact"
        );
        assert_eq!(
            store
                .get(digest, 7)
                .await
                .expect_err("bound enforced")
                .kind(),
            ErrorKind::TooLarge
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(fixture.0.join(digest.to_string()))
                    .expect("metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }

    #[tokio::test]
    async fn concurrent_publication_cleans_every_owned_temporary() {
        let fixture = Fixture::new();
        let store = Arc::new(FileBlobStore::new(&fixture.0).expect("absolute fixture"));
        let blob = Blob::new(b"artifact".to_vec(), 8).expect("bounded fixture");
        let mut tasks = Vec::new();
        for _ in 0..16 {
            let store = Arc::clone(&store);
            let blob = blob.clone();
            tasks.push(tokio::spawn(async move { store.put(blob).await }));
        }
        for task in tasks {
            task.await
                .expect("publication task should join")
                .expect("concurrent publication should converge");
        }
        let mut entries = tokio::fs::read_dir(&fixture.0).await.expect("read root");
        while let Some(entry) = entries.next_entry().await.expect("read entry") {
            assert!(
                !entry.file_name().to_string_lossy().starts_with(".tmp-"),
                "owned temporary leaked: {}",
                entry.path().display()
            );
        }
    }

    #[tokio::test]
    async fn publication_failure_cleans_its_owned_temporary() {
        let fixture = Fixture::new();
        let store = FileBlobStore::new(&fixture.0).expect("absolute fixture");
        let blob = Blob::new(b"artifact".to_vec(), 8).expect("bounded fixture");
        FAIL_BLOB_PUBLICATION.store(true, Ordering::SeqCst);

        let error = store.put(blob).await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Io);
        let mut entries = tokio::fs::read_dir(&fixture.0).await.expect("read root");
        while let Some(entry) = entries.next_entry().await.expect("read entry") {
            assert!(
                !entry.file_name().to_string_lossy().starts_with(".tmp-"),
                "failed publication leaked temporary: {}",
                entry.path().display()
            );
        }
    }

    #[tokio::test]
    async fn first_publication_creates_nested_root() {
        let fixture = Fixture::new();
        let root = fixture.0.join("first").join("second");
        let store = FileBlobStore::new(&root).expect("absolute fixture");
        let blob = Blob::new(b"artifact".to_vec(), 8).expect("bounded fixture");

        let digest = store.put(blob).await.expect("first publication");
        assert!(root.is_dir(), "nested root was created");
        assert!(
            root.join(digest.to_string()).is_file(),
            "blob was published"
        );
        // This verifies the creation path reaches publication. Power-loss
        // durability is provided by the Unix parent-directory syncs, not by
        // ordinary process-level tests.
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn rejects_symlinked_root() {
        let fixture = Fixture::new();
        let outside = fixture.0.with_extension("outside");
        tokio::fs::create_dir_all(&outside)
            .await
            .expect("create outside fixture");
        std::os::unix::fs::symlink(&outside, &fixture.0).expect("create root symlink fixture");
        let store = FileBlobStore::new(&fixture.0).expect("absolute fixture");

        assert_eq!(
            store
                .get(BlobDigest::of(b"expected"), 16)
                .await
                .expect_err("root symlink rejected")
                .kind(),
            ErrorKind::InvalidRoot
        );
        std::fs::remove_dir_all(outside).expect("remove outside fixture");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn rejects_symlinked_blob_path() {
        let fixture = Fixture::new();
        let store = FileBlobStore::new(&fixture.0).expect("absolute fixture");
        tokio::fs::create_dir_all(&fixture.0)
            .await
            .expect("create fixture");
        let digest = BlobDigest::of(b"expected");
        std::os::unix::fs::symlink("/dev/null", fixture.0.join(digest.to_string()))
            .expect("create symlink fixture");
        assert_eq!(
            store
                .get(digest, 16)
                .await
                .expect_err("symlink rejected")
                .kind(),
            ErrorKind::InvalidData
        );
    }

    #[tokio::test]
    async fn rejects_tampered_content() {
        let fixture = Fixture::new();
        let store = FileBlobStore::new(&fixture.0).expect("absolute fixture");
        tokio::fs::create_dir_all(&fixture.0)
            .await
            .expect("create fixture");
        let digest = BlobDigest::of(b"expected");
        tokio::fs::write(fixture.0.join(digest.to_string()), b"other")
            .await
            .expect("tamper fixture");
        assert_eq!(
            store
                .get(digest, 16)
                .await
                .expect_err("tampering rejected")
                .kind(),
            ErrorKind::InvalidData
        );
    }
}
