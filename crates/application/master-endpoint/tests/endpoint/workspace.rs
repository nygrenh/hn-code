//! A fake workspace, executor and process tool, and the blobs-fs spool adapter the
//! binary composes.

use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use agent::{
    Effect, EffectSet, OutputKind, Tool, ToolArgs, ToolContext, ToolDeadlines, ToolDescriptor,
    ToolName, ToolOutcome, ToolStatus,
    re_exports::{BoxFuture, OutputStream},
};
use blobs_fs::{FileBlobStore, FsLimits, Spool};
use exec::{
    CommandExecutor, CommandOutput, CommandRequest, CommandResult, CommandStatus, ExecutionIo,
    SpooledOutput, Termination,
};
use id_base::ToolCallId;
use master_runtime::SessionSpoolsFactory;
use runtime_base::BlockingPool;
use session_runtime::{SessionSpool, SessionSpools, SpoolKey};
use tokio::sync::Semaphore;
use worktree::{
    ApplyOutcome, ApplyRequest, CommitMessage, CommitOutcome, InspectRequest, Inspection,
    OperationControl, OutputSink, PrepareOutcome, PrepareRequest, PreparedWorkspace, RemoveOutcome,
    RemoveRequest, RepositoryInfo, RepositoryPath, Revision, RevisionTarget, Workspace,
    WorktreePath,
};

const BASE: &str = "1111111111111111111111111111111111111111";
const HEAD: &str = "2222222222222222222222222222222222222222";

fn not_faked() -> worktree::Error {
    worktree::Error::new(worktree::ErrorKind::Internal, "not faked")
}

/// Prepares create the worktree directory; a set gate holds every prepare until released.
#[derive(Default)]
pub(crate) struct FakeWorkspace {
    pub(crate) gate: Mutex<Option<Arc<Semaphore>>>,
    pub(crate) prepares: AtomicUsize,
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
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<PreparedWorkspace, worktree::Error>> {
        Box::pin(async move {
            let gate = self.gate.lock().unwrap().clone();
            if let Some(gate) = gate {
                tokio::select! {
                    permit = gate.acquire() => permit.unwrap().forget(),
                    () = control.cancellation().cancelled() => {
                        return Err(worktree::Error::new(
                            worktree::ErrorKind::Cancelled,
                            "cancelled",
                        ));
                    }
                }
            }
            self.prepares.fetch_add(1, Ordering::SeqCst);
            std::fs::create_dir_all(request.worktree().as_path()).unwrap();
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
        Box::pin(async { Ok(CommitOutcome::Committed(Revision::new(HEAD).unwrap())) })
    }

    fn apply<'a>(
        &'a self,
        _request: &'a ApplyRequest,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<ApplyOutcome, worktree::Error>> {
        Box::pin(async {
            Ok(ApplyOutcome::FastForwarded {
                from: Revision::new(BASE).unwrap(),
                to: Revision::new(HEAD).unwrap(),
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
        Box::pin(async move { Ok(Revision::new(text).unwrap()) })
    }

    fn remove<'a>(
        &'a self,
        _request: &'a RemoveRequest,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<RemoveOutcome, worktree::Error>> {
        Box::pin(async { Ok(RemoveOutcome::default()) })
    }
}

/// Writes `built` to the spool and live progress, then exits 0, or 1 for `false`.
pub(crate) struct FakeExecutor;

impl CommandExecutor for FakeExecutor {
    fn execute<'a>(
        &'a self,
        _root: &'a Path,
        request: CommandRequest,
        io: ExecutionIo<'a>,
    ) -> BoxFuture<'a, Result<CommandResult, exec::Error>> {
        let bytes = b"built\n".to_vec();
        let code = match request.command().as_argv() {
            Some((program, _)) if program == "false" => 1,
            _ => 0,
        };
        Box::pin(async move {
            io.spool().append(bytes.clone()).await?;
            io.progress().output(OutputStream::Stdout, &bytes);
            if io.cancellation().is_cancelled() {
                return Ok(CommandResult::new(
                    CommandStatus::Cancelled {
                        termination: Termination::Terminated,
                    },
                    CommandOutput::new(bytes.clone(), bytes.len() as u64, None)?,
                    Duration::from_millis(1),
                ));
            }
            let total = bytes.len() as u64;
            Ok(CommandResult::new(
                CommandStatus::Exited { code },
                CommandOutput::new(bytes, total, None)?,
                Duration::from_millis(1),
            ))
        })
    }
}

/// `run_command`: a process tool that needs approval in Agent mode and replies at once.
pub(crate) struct ProcessTool {
    descriptor: ToolDescriptor,
    pub(crate) invoked: AtomicUsize,
}

impl ProcessTool {
    pub(crate) fn new() -> Self {
        Self {
            descriptor: ToolDescriptor::try_new(
                ToolName::try_new("run_command").unwrap(),
                "runs a command",
                "{\"type\":\"object\"}",
                EffectSet::from(Effect::RunProcess),
                ToolDeadlines::try_new(Duration::from_secs(30), Duration::from_secs(60)).unwrap(),
                OutputKind::Text,
            )
            .unwrap(),
            invoked: AtomicUsize::new(0),
        }
    }
}

impl Tool for ProcessTool {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.descriptor
    }

    fn invoke<'a>(
        &'a self,
        _context: ToolContext<'a>,
        _args: ToolArgs,
    ) -> BoxFuture<'a, Result<ToolOutcome, agent::Error>> {
        self.invoked.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(ToolOutcome::new(ToolStatus::Ok, "ran")) })
    }
}

/// Opens a session's spools through its blob store, as the binary does.
pub(crate) struct FsSpoolsFactory(pub(crate) BlockingPool);

impl SessionSpoolsFactory for FsSpoolsFactory {
    fn open(&self, session_dir: &Path) -> Result<Arc<dyn SessionSpools>, master_runtime::Error> {
        let store =
            FileBlobStore::new(session_dir.to_path_buf(), self.0.clone(), FsLimits::DEFAULT)
                .map_err(|source| {
                    master_runtime::Error::new_with_source(
                        master_runtime::ErrorKind::Io,
                        "spool store not opened",
                        Some(Box::new(source)),
                    )
                })?;
        Ok(Arc::new(FsSpools(store)))
    }
}

struct FsSpools(FileBlobStore);

struct FsSpool(Spool);

fn spool_error(source: blobs_fs::Error) -> exec::Error {
    exec::Error::new_with_source(
        exec::ErrorKind::Spool,
        "spool failed",
        Some(Box::new(source)),
    )
}

fn blob_error(source: blobs_fs::Error) -> session_runtime::Error {
    session_runtime::Error::new_with_source(
        session_runtime::ErrorKind::Blob,
        "spool failed",
        Some(Box::new(source)),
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
