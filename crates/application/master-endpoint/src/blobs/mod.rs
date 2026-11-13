//! Session blob reads for `ReadBlob` (S3-2 §3.9).
use crate::prelude::*;

use std::{
    collections::HashMap,
    fmt,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use base::{BoxError, BoxFuture};
use blobs::{BlobDigest, BlobRange, BlobStore};
use id_base::SessionId;

/// Sizes remembered before the cache is cleared.
const MAX_CACHED_SIZES: usize = 1_024;

/// Reads ranges of a session's blobs. An open, object-safe port.
///
/// Only blobs stored for that session are visible, so an unknown digest and a digest of
/// another session read alike (no probing oracle).
pub trait BlobReader: Send + Sync {
    /// Reads up to `len` bytes of `digest` at `offset`; `Ok(None)` when the session holds
    /// no such blob. A range at the end returns no bytes.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Invalid`] with field `range` for an offset past the end, and
    /// [`ErrorKind::Io`] for a storage failure. Nothing is changed.
    fn read(
        &self,
        session: SessionId,
        digest: BlobDigest,
        offset: u64,
        len: usize,
    ) -> BoxFuture<'_, Result<Option<BlobRange>, Error>>;
}

/// A [`BlobReader`] over per-session [`BlobStore`]s under `<data dir>/sessions/<id>`.
pub struct StoreBlobReader<F> {
    sessions: PathBuf,
    open: F,
    sizes: Mutex<HashMap<(SessionId, BlobDigest), u64>>,
}

impl<F> fmt::Debug for StoreBlobReader<F> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoreBlobReader")
            .field("sessions", &self.sessions)
            .finish_non_exhaustive()
    }
}

impl<F> StoreBlobReader<F> {
    /// Opens each session's store with `open` under `data_dir/sessions`.
    pub fn new(data_dir: &Path, open: F) -> Self {
        Self {
            sessions: data_dir.join("sessions"),
            open,
            sizes: Mutex::new(HashMap::new()),
        }
    }

    fn cached(&self, key: (SessionId, BlobDigest)) -> Option<u64> {
        self.sizes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .copied()
    }

    fn remember(&self, key: (SessionId, BlobDigest), size: u64) {
        let mut sizes = self.sizes.lock().unwrap_or_else(PoisonError::into_inner);
        if sizes.len() >= MAX_CACHED_SIZES {
            sizes.clear();
        }
        sizes.insert(key, size);
    }
}

impl<F, B, E> BlobReader for StoreBlobReader<F>
where
    F: Fn(&Path) -> Result<B, E> + Send + Sync,
    B: BlobStore + 'static,
    E: Into<BoxError>,
{
    fn read(
        &self,
        session: SessionId,
        digest: BlobDigest,
        offset: u64,
        len: usize,
    ) -> BoxFuture<'_, Result<Option<BlobRange>, Error>> {
        Box::pin(async move {
            let store =
                (self.open)(&self.sessions.join(session.to_string())).map_err(|source| {
                    master_endpoint_err!(Io, "blob store not opened", source.into())
                })?;
            let key = (session, digest);
            let size = match self.cached(key) {
                Some(size) => size,
                None => {
                    let listed = store
                        .list()
                        .await
                        .map_err(|source| master_endpoint_err!(Io, "blobs not listed", source))?;
                    let Some(entry) = listed.iter().find(|entry| entry.info().digest() == digest)
                    else {
                        return Ok(None);
                    };
                    let size = entry.info().size();
                    self.remember(key, size);
                    size
                }
            };
            if offset > size {
                return Err(Error::invalid_field("range"));
            }
            let remaining = usize::try_from(size.saturating_sub(offset)).unwrap_or(usize::MAX);
            let len = len.min(remaining);
            if len == 0 {
                return Ok(Some(BlobRange::new(Vec::new(), size)));
            }
            store
                .open_range(digest, size, offset, len)
                .await
                .map(Some)
                .map_err(|source| master_endpoint_err!(Io, "blob not read", source))
        })
    }
}
