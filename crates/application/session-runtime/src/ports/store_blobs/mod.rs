//! [`SessionBlobs`] over a `BlobStore` and a session temp directory.
use crate::prelude::*;

use std::{fmt, fs, io::Write, path::PathBuf};

use base::BoxFuture;
use blobs::{BlobEntry, BlobStore, GcReport, GcRequest, PutExpect};
use runtime_base::BlockingPool;
use session::re_exports::{BlobRef, BlockId, MediaType};

use crate::SessionBlobs;

/// Bytes per `open_range` call, below the file store's chunk bound.
const READ_CHUNK: usize = 32 * 1024;

/// Writes bytes to a temp file on the blocking pool, then publishes them with `put_file`.
pub struct StoreBlobs<B> {
    store: B,
    tmp_dir: PathBuf,
    pool: BlockingPool,
    max_bytes: u64,
}

impl<B> StoreBlobs<B> {
    /// Uses `tmp_dir` (created on demand, inside the session directory) for staging.
    /// `max_bytes` caps one blob.
    pub fn new(store: B, tmp_dir: PathBuf, pool: BlockingPool, max_bytes: u64) -> Self {
        Self {
            store,
            tmp_dir,
            pool,
            max_bytes,
        }
    }
}

impl<B> fmt::Debug for StoreBlobs<B> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoreBlobs")
            .field("tmp_dir", &self.tmp_dir)
            .field("max_bytes", &self.max_bytes)
            .finish_non_exhaustive()
    }
}

impl<B: BlobStore> SessionBlobs for StoreBlobs<B> {
    fn put(&self, media_type: MediaType, bytes: Vec<u8>) -> BoxFuture<'_, Result<BlobRef, Error>> {
        Box::pin(async move {
            let name = BlockId::random()
                .map_err(|source| session_runtime_err!(Entropy, "no temp file name", source))?;
            let path = self.tmp_dir.join(format!("blob-{}", hex(name.as_bytes())));
            let dir = self.tmp_dir.clone();
            let staged = path.clone();
            self.pool
                .run("stage-blob", move || stage(&dir, &staged, &bytes))
                .await
                .map_err(|source| session_runtime_err!(Blob, "blob staging failed", source))?
                .map_err(|source| session_runtime_err!(Blob, "blob staging failed", source))?;
            let published = self
                .store
                .put_file(path.clone(), PutExpect::up_to(self.max_bytes))
                .await;
            let removed = self
                .pool
                .run("remove-staged-blob", move || remove(&path))
                .await;
            let info = published
                .map_err(|source| session_runtime_err!(Blob, "blob write failed", source))?;
            removed
                .map_err(|source| session_runtime_err!(Blob, "staged blob not removed", source))?
                .map_err(|source| session_runtime_err!(Blob, "staged blob not removed", source))?;
            Ok(BlobRef {
                digest: info.digest(),
                size: info.size(),
                media_type,
            })
        })
    }

    fn read_prefix(
        &self,
        blob: &BlobRef,
        max_bytes: usize,
    ) -> BoxFuture<'_, Result<Option<Vec<u8>>, Error>> {
        let (digest, size) = (blob.digest, blob.size);
        Box::pin(async move {
            let wanted = usize::try_from(size).map_or(max_bytes, |size| size.min(max_bytes));
            let mut bytes = Vec::with_capacity(wanted);
            while bytes.len() < wanted {
                let len = (wanted - bytes.len()).min(READ_CHUNK);
                let range = self
                    .store
                    .open_range(digest, size, bytes.len() as u64, len)
                    .await
                    .map_err(|source| session_runtime_err!(Blob, "blob read failed", source))?;
                let chunk = range.into_bytes();
                if chunk.is_empty() {
                    break;
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(Some(bytes))
        })
    }

    fn read_range(
        &self,
        blob: &BlobRef,
        offset: u64,
        len: usize,
    ) -> BoxFuture<'_, Result<Option<Vec<u8>>, Error>> {
        let digest = blob.digest;
        let size = blob.size;
        Box::pin(async move {
            if len > READ_CHUNK || offset.checked_add(len as u64).is_none() {
                return Err(session_runtime_err!(Blob, "blob range is invalid"));
            }
            self.store
                .open_range(digest, size, offset.min(size), len)
                .await
                .map(|range| Some(range.into_bytes()))
                .map_err(|source| session_runtime_err!(Blob, "blob read failed", source))
        })
    }

    fn list(&self) -> BoxFuture<'_, Result<Vec<BlobEntry>, Error>> {
        Box::pin(async move {
            self.store
                .list()
                .await
                .map_err(|source| session_runtime_err!(Blob, "blobs not listed", source))
        })
    }

    fn collect_garbage(&self, request: GcRequest) -> BoxFuture<'_, Result<GcReport, Error>> {
        Box::pin(async move {
            self.store
                .collect_garbage(request)
                .await
                .map_err(|source| session_runtime_err!(Blob, "blob garbage not collected", source))
        })
    }
}

fn stage(dir: &std::path::Path, path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn remove(path: &std::path::Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
