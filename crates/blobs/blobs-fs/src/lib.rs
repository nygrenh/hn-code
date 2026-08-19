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

#[derive(Clone, Debug)]
/// Content-addressed filesystem store with private Unix permissions.
pub struct FileBlobStore {
    root: PathBuf,
}

impl FileBlobStore {
    /// Creates an adapter rooted at an absolute path.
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
            tokio::fs::create_dir_all(&self.root)
                .await
                .map_err(io_error)?;
            #[cfg(unix)]
            tokio::fs::set_permissions(
                &self.root,
                <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
            )
            .await
            .map_err(io_error)?;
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
            file.write_all(blob.bytes()).await.map_err(io_error)?;
            file.sync_all().await.map_err(io_error)?;
            drop(file);
            let publish = tokio::fs::hard_link(&temporary, &destination).await;
            let _cleanup = tokio::fs::remove_file(&temporary).await;
            match publish {
                Ok(()) => Ok(digest),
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
        })
    }
    fn get<'a>(
        &'a self,
        digest: BlobDigest,
        max_size: usize,
    ) -> BoxFuture<'a, Result<Option<Blob>, Error>> {
        Box::pin(async move {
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
    use std::sync::atomic::{AtomicU64, Ordering};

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
