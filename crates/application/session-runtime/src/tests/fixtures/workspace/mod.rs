//! Fakes for the workspace port, the executor and tools; the real blobs-fs spool adapter.
use crate::prelude::*;

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use agent::{
    EffectSet, OutputKind, Tool, ToolArgs, ToolContext, ToolDeadlines, ToolDescriptor, ToolName,
    ToolOutcome, ToolStatus,
    re_exports::{BoxFuture, OutputStream},
};
use blobs_fs::{FileBlobStore, Spool};
use exec::{
    CommandExecutor, CommandOutput, CommandRequest, CommandResult, CommandStatus, ExecutionIo,
    SpooledOutput, Termination,
};
use session::re_exports::ToolCallId;
use tokio::sync::Semaphore;
use worktree::{
    ApplyOutcome, ApplyRequest, CommitMessage, CommitOutcome, InspectRequest, Inspection,
    OperationControl, OutputSink, PrepareOutcome, PrepareRequest, PreparedWorkspace, RemoveOutcome,
    RemoveRequest, RepositoryInfo, RepositoryPath, Revision, RevisionTarget, Workspace,
    WorktreePath,
};

use crate::{SessionSpool, SessionSpools, SpoolKey};

pub(crate) const BASE: &str = "1111111111111111111111111111111111111111";
pub(crate) const HEAD: &str = "2222222222222222222222222222222222222222";

fn unsupported() -> worktree::Error {
    worktree::Error::new(worktree::ErrorKind::Internal, "not faked")
}

/// Records calls; `prepare` creates the worktree directory.
#[derive(Default)]
pub(crate) struct FakeWorkspace {
    pub(crate) prepares: AtomicUsize,
    pub(crate) commits: AtomicUsize,
    pub(crate) applies: AtomicUsize,
    /// When set, `prepare` waits for a permit first.
    pub(crate) gate: Mutex<Option<Arc<Semaphore>>>,
}

impl FakeWorkspace {
    pub(crate) fn prepares(&self) -> usize {
        self.prepares.load(Ordering::SeqCst)
    }
}

impl Workspace for FakeWorkspace {
    fn probe<'a>(
        &'a self,
        _path: &'a RepositoryPath,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<RepositoryInfo, worktree::Error>> {
        Box::pin(async { Err(unsupported()) })
    }

    fn prepare<'a>(
        &'a self,
        request: &'a PrepareRequest,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<PreparedWorkspace, worktree::Error>> {
        Box::pin(async move {
            let gate = self.gate.lock().expect("lock").clone();
            if let Some(gate) = gate {
                let _permit = gate.acquire().await.expect("gate open");
            }
            self.prepares.fetch_add(1, Ordering::SeqCst);
            let existed = request.worktree().as_path().exists();
            std::fs::create_dir_all(request.worktree().as_path()).expect("worktree dir");
            Ok(PreparedWorkspace::new(
                request.worktree().clone(),
                request.branch().clone(),
                request.base().clone(),
                request.base().clone(),
                if existed {
                    PrepareOutcome::Existing
                } else {
                    PrepareOutcome::Created
                },
            ))
        })
    }

    fn inspect<'a>(
        &'a self,
        _request: &'a InspectRequest,
        _sink: &'a mut dyn OutputSink,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<Inspection, worktree::Error>> {
        Box::pin(async { Err(unsupported()) })
    }

    fn commit<'a>(
        &'a self,
        _worktree: &'a WorktreePath,
        _message: &'a CommitMessage,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<CommitOutcome, worktree::Error>> {
        Box::pin(async move {
            self.commits.fetch_add(1, Ordering::SeqCst);
            Ok(CommitOutcome::Committed(Revision::new(HEAD).expect("rev")))
        })
    }

    fn apply<'a>(
        &'a self,
        _request: &'a ApplyRequest,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<ApplyOutcome, worktree::Error>> {
        Box::pin(async move {
            self.applies.fetch_add(1, Ordering::SeqCst);
            Ok(ApplyOutcome::FastForwarded {
                from: Revision::new(BASE).expect("rev"),
                to: Revision::new(HEAD).expect("rev"),
            })
        })
    }

    fn revision<'a>(
        &'a self,
        target: &'a RevisionTarget,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<Revision, worktree::Error>> {
        let revision = match target {
            RevisionTarget::Branch { .. } => BASE,
            RevisionTarget::WorktreeHead(_) => HEAD,
        };
        Box::pin(async move { Ok(Revision::new(revision).expect("rev")) })
    }

    fn remove<'a>(
        &'a self,
        _request: &'a RemoveRequest,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<RemoveOutcome, worktree::Error>> {
        Box::pin(async { Ok(RemoveOutcome::default()) })
    }
}

/// What the fake executor does with a command.
#[derive(Clone, Debug)]
pub(crate) enum Run {
    /// Writes the bytes to stdout and exits with the code.
    Exit(Vec<u8>, i32),
    /// Writes the bytes, then waits for cancellation.
    Hang(Vec<u8>),
}

/// Writes to the spool and progress like a process would.
pub(crate) struct FakeExecutor {
    pub(crate) run: Mutex<Run>,
    pub(crate) calls: AtomicUsize,
}

impl Default for FakeExecutor {
    fn default() -> Self {
        Self {
            run: Mutex::new(Run::Exit(b"ok\n".to_vec(), 0)),
            calls: AtomicUsize::new(0),
        }
    }
}

impl CommandExecutor for FakeExecutor {
    fn execute<'a>(
        &'a self,
        _root: &'a std::path::Path,
        _request: CommandRequest,
        io: ExecutionIo<'a>,
    ) -> BoxFuture<'a, Result<CommandResult, exec::Error>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let run = self.run.lock().expect("lock").clone();
        Box::pin(async move {
            let (bytes, code) = match run {
                Run::Exit(bytes, code) => (bytes, Some(code)),
                Run::Hang(bytes) => (bytes, None),
            };
            io.spool().append(bytes.clone()).await?;
            io.progress().output(OutputStream::Stdout, &bytes);
            let status = match code {
                Some(code) => CommandStatus::Exited { code },
                None => {
                    io.cancellation().cancelled().await;
                    CommandStatus::Cancelled {
                        termination: Termination::Terminated,
                    }
                }
            };
            let total = u64::try_from(bytes.len()).expect("small");
            let output = CommandOutput::new(bytes, total, None)?;
            Ok(CommandResult::new(status, output, Duration::from_millis(1)))
        })
    }
}

/// The binary's spool adapter over `blobs-fs`, as B4.6 composes it.
pub(crate) struct FsSpools(pub(crate) FileBlobStore);

struct FsSpool(Spool);

fn spool_error(source: blobs_fs::Error) -> exec::Error {
    error_base::translate::<_, exec::Error>(source, exec::ErrorKind::Spool, "spool failed")
}

fn blob_error(source: blobs_fs::Error) -> Error {
    session_runtime_err!(Blob, "spool failed", source)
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
    fn tail(&self, max: usize) -> BoxFuture<'_, Result<Vec<u8>, Error>> {
        Box::pin(async move { self.0.tail(max).await.map_err(blob_error) })
    }

    fn discard(&self) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move { self.0.discard().await.map_err(blob_error) })
    }
}

impl SessionSpools for FsSpools {
    fn open(&self, key: SpoolKey) -> BoxFuture<'_, Result<Arc<dyn SessionSpool>, Error>> {
        Box::pin(async move {
            let key = blobs_fs::SpoolKey::from(ToolCallId::from_bytes(key.into_bytes()));
            let spool = self.0.open_spool(key).await.map_err(blob_error)?;
            Ok(Arc::new(FsSpool(spool)) as Arc<dyn SessionSpool>)
        })
    }

    fn keys(&self) -> BoxFuture<'_, Result<Vec<SpoolKey>, Error>> {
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

/// What a fake tool does.
#[derive(Clone, Debug)]
pub(crate) enum Act {
    /// Returns at once.
    Reply,
    /// Writes to its spool and live output, then waits for cancellation.
    SpoolAndHang(Vec<u8>),
    /// Waits for a permit, then returns.
    Gate(Arc<Semaphore>),
}

/// A registry tool with chosen effects.
pub(crate) struct FakeTool {
    descriptor: ToolDescriptor,
    act: Act,
    pub(crate) invoked: AtomicUsize,
}

impl FakeTool {
    pub(crate) fn new(name: &str, effects: EffectSet, act: Act) -> Self {
        let descriptor = ToolDescriptor::try_new(
            ToolName::try_new(name).expect("name"),
            "a fake tool",
            "{\"type\":\"object\"}",
            effects,
            ToolDeadlines::try_new(Duration::from_secs(30), Duration::from_secs(60))
                .expect("deadlines"),
            OutputKind::Text,
        )
        .expect("descriptor");
        Self {
            descriptor,
            act,
            invoked: AtomicUsize::new(0),
        }
    }
}

impl Tool for FakeTool {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.descriptor
    }

    fn invoke<'a>(
        &'a self,
        context: ToolContext<'a>,
        _args: ToolArgs,
    ) -> BoxFuture<'a, Result<ToolOutcome, agent::Error>> {
        self.invoked.fetch_add(1, Ordering::SeqCst);
        let act = self.act.clone();
        Box::pin(async move {
            match act {
                Act::Reply => Ok(ToolOutcome::new(ToolStatus::Ok, "done")),
                Act::SpoolAndHang(bytes) => {
                    context.spool().append(bytes.clone()).await.expect("spool");
                    context.progress().output(OutputStream::Stdout, &bytes);
                    context.cancellation().cancelled().await;
                    Ok(ToolOutcome::new(ToolStatus::Cancelled, "cancelled"))
                }
                Act::Gate(gate) => {
                    let _permit = gate.acquire().await.expect("gate open");
                    Ok(ToolOutcome::new(ToolStatus::Ok, "done"))
                }
            }
        })
    }
}
