//! A fake workspace and executor, and the blobs-fs spool adapter the binary composes.
use crate::prelude::*;

use std::{
    path::Path,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use base::BoxFuture;
use blobs_fs::{FileBlobStore, FsLimits, Spool};
use exec::{
    CommandExecutor, CommandOutput, CommandRequest, CommandResult, CommandStatus, ExecutionIo,
    OutputStream, SpooledOutput,
};
use id_base::ToolCallId;
use runtime_base::BlockingPool;
use session_runtime::{SessionSpool, SessionSpools, SpoolKey};
use worktree::{
    ApplyOutcome, ApplyRequest, CommitMessage, CommitOutcome, InspectRequest, Inspection,
    OperationControl, OutputSink, PrepareOutcome, PrepareRequest, PreparedWorkspace, RemoveOutcome,
    RemoveRequest, RepositoryInfo, RepositoryPath, Revision, RevisionTarget, Workspace,
    WorktreePath,
};

use crate::SessionSpoolsFactory;

const BASE: &str = "1111111111111111111111111111111111111111";
const HEAD: &str = "2222222222222222222222222222222222222222";

fn not_faked() -> worktree::Error {
    worktree::Error::new(worktree::ErrorKind::Internal, "not faked")
}

fn revision(text: &str) -> Result<Revision, worktree::Error> {
    Revision::new(text)
}

/// Records prepares; each one takes `prepare_delay` and counts its overlap with others.
#[derive(Default)]
pub(crate) struct FakeWorkspace {
    prepares: AtomicUsize,
    running: AtomicUsize,
    max_running: AtomicUsize,
    prepare_delay: Mutex<Duration>,
    repositories: Mutex<Vec<String>>,
    removed_branches: Mutex<Vec<String>>,
    remove_failure: Mutex<Option<worktree::ErrorKind>>,
}

impl FakeWorkspace {
    pub(crate) fn prepares(&self) -> usize {
        self.prepares.load(Ordering::SeqCst)
    }

    /// The most prepares that ran at once.
    pub(crate) fn max_concurrent(&self) -> usize {
        self.max_running.load(Ordering::SeqCst)
    }

    pub(crate) fn set_prepare_delay(&self, delay: Duration) {
        *self
            .prepare_delay
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = delay;
    }

    /// The branches removes were asked for, in order.
    pub(crate) fn removed_branches(&self) -> Vec<String> {
        self.removed_branches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Makes every later remove fail with `kind`; `None` lets them succeed.
    pub(crate) fn fail_removes(&self, kind: Option<worktree::ErrorKind>) {
        *self
            .remove_failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = kind;
    }

    /// The repositories prepares were asked for, in order.
    pub(crate) fn repositories(&self) -> Vec<String> {
        self.repositories
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Workspace for FakeWorkspace {
    fn probe<'a>(
        &'a self,
        _path: &'a RepositoryPath,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<RepositoryInfo, worktree::Error>> {
        Box::pin(async { Err(not_faked()) })
    }

    fn prepare<'a>(
        &'a self,
        request: &'a PrepareRequest,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<PreparedWorkspace, worktree::Error>> {
        Box::pin(async move {
            let running = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_running.fetch_max(running, Ordering::SeqCst);
            self.repositories
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(request.repository().as_path().display().to_string());
            let delay = *self
                .prepare_delay
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            tokio::time::sleep(delay).await;
            let created = std::fs::create_dir_all(request.worktree().as_path());
            self.running.fetch_sub(1, Ordering::SeqCst);
            self.prepares.fetch_add(1, Ordering::SeqCst);
            created.map_err(|source| {
                worktree::Error::new_with_source(
                    worktree::ErrorKind::Io,
                    "worktree not created",
                    Some(Box::new(source)),
                )
            })?;
            Ok(PreparedWorkspace::new(
                request.worktree().clone(),
                request.branch().clone(),
                request.base().clone(),
                request.base().clone(),
                PrepareOutcome::Created,
            ))
        })
    }

    fn inspect<'a>(
        &'a self,
        _request: &'a InspectRequest,
        _sink: &'a mut dyn OutputSink,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<Inspection, worktree::Error>> {
        Box::pin(async { Err(not_faked()) })
    }

    fn commit<'a>(
        &'a self,
        _worktree: &'a WorktreePath,
        _message: &'a CommitMessage,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<CommitOutcome, worktree::Error>> {
        Box::pin(async { Ok(CommitOutcome::Committed(revision(HEAD)?)) })
    }

    fn apply<'a>(
        &'a self,
        _request: &'a ApplyRequest,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<ApplyOutcome, worktree::Error>> {
        Box::pin(async {
            Ok(ApplyOutcome::FastForwarded {
                from: revision(BASE)?,
                to: revision(HEAD)?,
            })
        })
    }

    fn revision<'a>(
        &'a self,
        target: &'a RevisionTarget,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<Revision, worktree::Error>> {
        let text = match target {
            RevisionTarget::Branch { .. } => BASE,
            RevisionTarget::WorktreeHead(_) => HEAD,
        };
        Box::pin(async move { revision(text) })
    }

    fn remove<'a>(
        &'a self,
        request: &'a RemoveRequest,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<RemoveOutcome, worktree::Error>> {
        Box::pin(async move {
            self.removed_branches
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(request.branch().as_str().to_owned());
            let failure = self
                .remove_failure
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            match failure {
                Some(kind) => Err(worktree::Error::new(kind, "injected remove failure")),
                // Neither a worktree nor a branch existed: still a success.
                None => Ok(RemoveOutcome::default()),
            }
        })
    }
}

/// Writes `ok\n` to the spool and progress and exits 0.
#[derive(Default)]
pub(crate) struct FakeExecutor {
    calls: AtomicUsize,
}

impl FakeExecutor {
    pub(crate) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl CommandExecutor for FakeExecutor {
    fn execute<'a>(
        &'a self,
        _root: &'a Path,
        _request: CommandRequest,
        io: ExecutionIo<'a>,
    ) -> BoxFuture<'a, Result<CommandResult, exec::Error>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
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
