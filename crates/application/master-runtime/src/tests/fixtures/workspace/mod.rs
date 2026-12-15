//! A fake change tracker and executor, and the blobs-fs spool adapter the binary composes.
use crate::prelude::*;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use base::BoxFuture;
use blobs_fs::{FileBlobStore, FsLimits, Spool};
use exec::{
    CommandExecutor, CommandOutput, CommandRequest, CommandResult, CommandStatus, ExecutionIo,
    OutputStream, SpooledOutput,
};
use folder::{ChangeTracker, Changes, OperationControl, Snapshot, TrackRequest};
use id_base::ToolCallId;
use runtime_base::BlockingPool;
use session_runtime::{SessionSpool, SessionSpools, SpoolKey};

use crate::SessionSpoolsFactory;

/// Sees no changes in any folder.
#[derive(Debug, Default)]
pub(crate) struct FakeTracker;

impl ChangeTracker for FakeTracker {
    fn snapshot<'a>(
        &'a self,
        _request: &'a TrackRequest,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<Snapshot, folder::Error>> {
        Box::pin(async { Ok(Snapshot::new("before")) })
    }

    fn changes<'a>(
        &'a self,
        _request: &'a TrackRequest,
        _before: &'a Snapshot,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<Changes, folder::Error>> {
        Box::pin(async { Ok(Changes::default()) })
    }
}

/// Writes `ok\n` to the spool and progress and exits 0.
#[derive(Default)]
pub(crate) struct FakeExecutor {
    roots: Mutex<Vec<PathBuf>>,
}

impl FakeExecutor {
    /// The directory each command ran in, in order.
    pub(crate) fn roots(&self) -> Vec<PathBuf> {
        self.roots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl CommandExecutor for FakeExecutor {
    fn execute<'a>(
        &'a self,
        root: &'a Path,
        _request: CommandRequest,
        io: ExecutionIo<'a>,
    ) -> BoxFuture<'a, Result<CommandResult, exec::Error>> {
        self.roots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(root.to_path_buf());
        Box::pin(async move {
            let bytes = b"ok\n".to_vec();
            io.spool().append(bytes.clone()).await?;
            io.progress().output(OutputStream::Stdout, &bytes);
            let total = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
            let output = CommandOutput::new(bytes, total, None)?;
            Ok(CommandResult::new(
                CommandStatus::Exited { code: 0 },
                output,
                Duration::from_millis(1),
            ))
        })
    }
}

/// Opens a session's spools through its blob store, as the binary does.
pub(crate) struct FsSpoolsFactory(pub(crate) BlockingPool);

impl SessionSpoolsFactory for FsSpoolsFactory {
    fn open(&self, session_dir: &Path) -> Result<Arc<dyn SessionSpools>, Error> {
        let store =
            FileBlobStore::new(session_dir.to_path_buf(), self.0.clone(), FsLimits::DEFAULT)
                .map_err(|source| master_runtime_err!(Io, "spool store not opened", source))?;
        Ok(Arc::new(FsSpools(store)))
    }
}

struct FsSpools(FileBlobStore);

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
