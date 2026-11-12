//! [`SessionBlobs`] over a `BlobStore` and a session temp directory.
use crate::prelude::*;

use std::{fmt, fs, io::Write, path::PathBuf};

use base::BoxFuture;
use blobs::{BlobStore, PutExpect};
use runtime_base::BlockingPool;
use session::re_exports::{BlobRef, BlockId, MediaType};

use crate::SessionBlobs;

const TEXT_MEDIA_TYPE: &str = "text/plain";

/// Writes text to a temp file on the blocking pool, then publishes it with `put_file`.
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
    fn put_text(&self, text: String) -> BoxFuture<'_, Result<BlobRef, Error>> {
        Box::pin(async move {
            let name = BlockId::random()
                .map_err(|source| session_runtime_err!(Entropy, "no temp file name", source))?;
            let path = self.tmp_dir.join(format!("text-{}", hex(name.as_bytes())));
            let dir = self.tmp_dir.clone();
            let staged = path.clone();
            self.pool
                .run("stage-blob-text", move || {
                    stage(&dir, &staged, text.as_bytes())
                })
                .await
                .map_err(|source| session_runtime_err!(Blob, "blob staging failed", source))?
                .map_err(|source| session_runtime_err!(Blob, "blob staging failed", source))?;
            let published = self
                .store
                .put_file(path.clone(), PutExpect::up_to(self.max_bytes))
                .await;
            let removed = self
                .pool
                .run("remove-staged-text", move || remove(&path))
                .await;
            let info = published
                .map_err(|source| session_runtime_err!(Blob, "blob write failed", source))?;
            removed
                .map_err(|source| session_runtime_err!(Blob, "staged text not removed", source))?
                .map_err(|source| session_runtime_err!(Blob, "staged text not removed", source))?;
            let media_type = MediaType::new(TEXT_MEDIA_TYPE)
                .map_err(|source| session_runtime_err!(Internal, "invalid media type", source))?;
            Ok(BlobRef {
                digest: info.digest(),
                size: info.size(),
                media_type,
            })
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
