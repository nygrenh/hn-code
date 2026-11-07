use crate::prelude::*;

use std::{fmt, path::PathBuf, sync::Arc};

use base::BoxFuture;
use blobs::{
    BlobDigest, BlobEntry, BlobInfo, BlobRange, BlobStore, GcReport, GcRequest, PutExpect,
};
use runtime_base::BlockingPool;

use crate::{layout::Layout, shared::Shared};

pub(crate) mod ops;

/// Blob store rooted at one session directory.
///
/// Blobs live at `blobs/sha256/<hh>/<64 hex>` (mode 0600) and are written
/// temp file, fsync, link, directory fsync, so a digest path is either absent
/// or complete. Clones share state; use [`Self::upload_stage`] and
/// [`Self::open_spool`] for the other session files.
#[derive(Clone)]
pub struct FileBlobStore {
    pub(crate) shared: Arc<Shared>,
}

impl FileBlobStore {
    /// Creates a store for the absolute session directory `session_dir`.
    ///
    /// Performs no I/O; directories are created on first write. Path
    /// components are always derived from typed ids, so no caller string can
    /// escape `session_dir`. A symlinked directory in the tree is rejected.
    ///
    /// # Errors
    /// Returns [`ErrorKind::InvalidRoot`] when `session_dir` is not absolute.
    ///
    /// # Panics
    /// Never panics.
    pub fn new(
        session_dir: impl Into<PathBuf>,
        pool: BlockingPool,
        limits: FsLimits,
    ) -> Result<Self, Error> {
        let layout = Layout::new(session_dir.into())?;
        Ok(Self {
            shared: Arc::new(Shared::new(layout, limits, pool)),
        })
    }

    /// Returns the upload stage over the same session directory.
    pub fn upload_stage(&self) -> FileUploadStage {
        FileUploadStage::new(Arc::clone(&self.shared))
    }

    /// Returns the configured limits.
    pub fn limits(&self) -> FsLimits {
        self.shared.limits
    }
}

impl fmt::Debug for FileBlobStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FileBlobStore")
            .field("root", &self.shared.layout.root())
            .field("limits", &self.shared.limits)
            .finish()
    }
}

impl BlobStore for FileBlobStore {
    type Error = Error;

    /// See [`BlobStore::put_file`]. Adds [`ErrorKind::TooLarge`],
    /// [`ErrorKind::QuotaExceeded`], [`ErrorKind::DigestMismatch`] and
    /// [`ErrorKind::SizeMismatch`]. A failure removes the private temp file.
    fn put_file<'a>(
        &'a self,
        source: PathBuf,
        expect: PutExpect,
    ) -> BoxFuture<'a, Result<BlobInfo, Error>> {
        Box::pin(async move {
            self.shared
                .blocking("blobs.put_file", move |shared| {
                    ops::put_file(shared, &source, expect)
                })
                .await
        })
    }

    /// See [`BlobStore::open_range`]. A stored size that differs from `size`
    /// is [`ErrorKind::Corrupt`].
    fn open_range<'a>(
        &'a self,
        digest: BlobDigest,
        size: u64,
        offset: u64,
        len: usize,
    ) -> BoxFuture<'a, Result<BlobRange, Error>> {
        Box::pin(async move {
            self.shared
                .blocking("blobs.open_range", move |shared| {
                    ops::open_range(shared, digest, size, offset, len)
                })
                .await
        })
    }

    fn exists<'a>(&'a self, digest: BlobDigest) -> BoxFuture<'a, Result<bool, Error>> {
        Box::pin(async move {
            self.shared
                .blocking("blobs.exists", move |shared| ops::exists(shared, digest))
                .await
        })
    }

    fn list<'a>(&'a self) -> BoxFuture<'a, Result<Vec<BlobEntry>, Error>> {
        Box::pin(async move { self.shared.blocking("blobs.list", ops::list).await })
    }

    fn delete<'a>(&'a self, digest: BlobDigest) -> BoxFuture<'a, Result<bool, Error>> {
        Box::pin(async move {
            self.shared
                .blocking("blobs.delete", move |shared| ops::delete(shared, digest))
                .await
        })
    }

    fn collect_garbage<'a>(&'a self, request: GcRequest) -> BoxFuture<'a, Result<GcReport, Error>> {
        Box::pin(async move {
            self.shared
                .blocking("blobs.gc", move |shared| {
                    ops::collect_garbage(shared, &request)
                })
                .await
        })
    }
}

const fn _assert_send_sync<T: Send + Sync>() {}
const _: () = _assert_send_sync::<FileBlobStore>();
