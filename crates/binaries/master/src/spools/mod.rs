//! The session spool adapter: `blobs-fs` spools behind the session-runtime spool ports.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{fmt, path::Path, sync::Arc};

use base::BoxFuture;
use blobs_fs::{FileBlobStore, Spool};
use exec::SpooledOutput;
use id_base::ToolCallId;
use session_runtime::{SessionSpool, SessionSpools, SpoolKey};

/// Opens each session directory's spools through its blob store.
pub(crate) struct FsSpoolsFactory<F> {
    open: F,
}

impl<F> FsSpoolsFactory<F> {
    pub(crate) const fn new(open: F) -> Self {
        Self { open }
    }
}

impl<F> fmt::Debug for FsSpoolsFactory<F> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FsSpoolsFactory")
    }
}

impl<F> master_runtime::SessionSpoolsFactory for FsSpoolsFactory<F>
where
    F: Fn(&Path) -> Result<FileBlobStore, blobs_fs::Error> + Send + Sync,
{
    fn open(&self, session_dir: &Path) -> Result<Arc<dyn SessionSpools>, master_runtime::Error> {
        let store = (self.open)(session_dir).map_err(|source| {
            error_base::translate::<_, master_runtime::Error>(
                source,
                master_runtime::ErrorKind::Io,
                "spool store not opened",
            )
        })?;
        Ok(Arc::new(FsSpools(store)))
    }
}

/// One session's spool directory.
struct FsSpools(FileBlobStore);

/// One open spool file.
struct FsSpool(Spool);

fn spool_error(source: blobs_fs::Error) -> exec::Error {
    error_base::translate::<_, exec::Error>(source, exec::ErrorKind::Spool, "spool failed")
}

fn blob_error(source: blobs_fs::Error) -> session_runtime::Error {
    error_base::translate::<_, session_runtime::Error>(
        source,
        session_runtime::ErrorKind::Blob,
        "spool failed",
    )
}

impl exec::OutputSpool for FsSpool {
    fn append(&self, chunk: Vec<u8>) -> BoxFuture<'_, Result<(), exec::Error>> {
        Box::pin(async move { self.0.append(chunk).await.map(drop).map_err(spool_error) })
    }

    fn publish(&self) -> BoxFuture<'_, Result<SpooledOutput, exec::Error>> {
        Box::pin(async move {
            let info = self.0.into_blob().await.map_err(spool_error)?;
            Ok(SpooledOutput::new(
                info.digest(),
                info.size(),
                self.0.truncated(),
            ))
        })
    }
}

impl SessionSpool for FsSpool {
    fn tail(&self, max: usize) -> BoxFuture<'_, Result<Vec<u8>, session_runtime::Error>> {
        Box::pin(async move { self.0.tail(max).await.map_err(blob_error) })
    }

    fn discard(&self) -> BoxFuture<'_, Result<(), session_runtime::Error>> {
        Box::pin(async move { self.0.discard().await.map_err(blob_error) })
    }
}

impl SessionSpools for FsSpools {
    fn open(
        &self,
        key: SpoolKey,
    ) -> BoxFuture<'_, Result<Arc<dyn SessionSpool>, session_runtime::Error>> {
        Box::pin(async move {
            let key = blobs_fs::SpoolKey::from(ToolCallId::from_bytes(key.into_bytes()));
            let spool = self.0.open_spool(key).await.map_err(blob_error)?;
            Ok(Arc::new(FsSpool(spool)) as Arc<dyn SessionSpool>)
        })
    }

    fn keys(&self) -> BoxFuture<'_, Result<Vec<SpoolKey>, session_runtime::Error>> {
        Box::pin(async move {
            let keys = self.0.spool_keys().await.map_err(blob_error)?;
            Ok(keys
                .into_iter()
                .filter_map(|key| key.to_string().parse::<ToolCallId>().ok())
                .map(SpoolKey::from)
                .collect())
        })
    }
}
