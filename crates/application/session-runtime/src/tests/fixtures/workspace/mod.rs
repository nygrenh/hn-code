//! Fakes for the change tracker, the executor and tools; the real blobs-fs spool adapter.
use crate::prelude::*;

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use agent::{
    EffectSet, OperationEnd, OperationKind, OutputKind, Tool, ToolArgs, ToolContext, ToolDeadlines,
    ToolDescriptor, ToolName, ToolOutcome, ToolStatus,
    re_exports::{BoxFuture, OutputStream},
};
use blobs_fs::{FileBlobStore, Spool};
use exec::{
    CommandExecutor, CommandOutput, CommandRequest, CommandResult, CommandStatus, ExecutionIo,
    SpooledOutput, Termination,
};
use folder::{ChangeTracker, Changes, OperationControl, Snapshot, TrackRequest};
use session::re_exports::ToolCallId;
use tokio::sync::Semaphore;

use super::WAIT;
use crate::{SessionSpool, SessionSpools, SpoolKey};

/// Reports the changes a test sets; fails every call once `failing` is set.
#[derive(Default)]
pub(crate) struct FakeTracker {
    pub(crate) snapshots: AtomicUsize,
    pub(crate) comparisons: AtomicUsize,
    pub(crate) changes: Mutex<Changes>,
    pub(crate) failing: AtomicBool,
}

impl FakeTracker {
    fn answer<T: Send>(&self, value: T) -> Result<T, folder::Error> {
        if self.failing.load(Ordering::SeqCst) {
            return Err(folder::Error::new(folder::ErrorKind::Git, "git failed"));
        }
        Ok(value)
    }
}

impl ChangeTracker for FakeTracker {
    fn snapshot<'a>(
        &'a self,
        _request: &'a TrackRequest,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<Snapshot, folder::Error>> {
        self.snapshots.fetch_add(1, Ordering::SeqCst);
        let answer = self.answer(Snapshot::new("before"));
        Box::pin(async { answer })
    }

    fn changes<'a>(
        &'a self,
        _request: &'a TrackRequest,
        _before: &'a Snapshot,
        _control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<Changes, folder::Error>> {
        self.comparisons.fetch_add(1, Ordering::SeqCst);
        let answer = self.answer(self.changes.lock().expect("lock").clone());
        Box::pin(async { answer })
    }
}

/// What the fake executor does with a command.
#[derive(Clone, Debug)]
pub(crate) enum Run {
    /// Writes the bytes to stdout and exits with the code.
    Exit(Vec<u8>, i32),
    /// Writes the bytes, then waits for cancellation.
    Hang(Vec<u8>),
    /// Fails to clean up; the test gives the closed notice.
    Uncleaned,
}

/// Writes to the spool and progress like a process would.
pub(crate) struct FakeExecutor {
    pub(crate) run: Mutex<Run>,
    pub(crate) calls: AtomicUsize,
    /// The notice of the last uncleaned command.
    pub(crate) closed: Mutex<Option<exec::ClosedNotice>>,
    /// Each launch waits for a permit and uses it up.
    pub(crate) slot: Mutex<Option<Arc<Semaphore>>>,
    /// What the last launched command got.
    pub(crate) environment: Mutex<Option<exec::Environment>>,
}

impl Default for FakeExecutor {
    fn default() -> Self {
        Self {
            run: Mutex::new(Run::Exit(b"ok\n".to_vec(), 0)),
            calls: AtomicUsize::new(0),
            closed: Mutex::new(None),
            slot: Mutex::new(None),
            environment: Mutex::new(None),
        }
    }
}

impl CommandExecutor for FakeExecutor {
    fn execute<'a>(
        &'a self,
        _root: &'a std::path::Path,
        request: CommandRequest,
        io: ExecutionIo<'a>,
    ) -> BoxFuture<'a, Result<CommandResult, exec::Error>> {
        let slot = self.slot.lock().expect("lock").clone();
        let run = self.run.lock().expect("lock").clone();
        Box::pin(async move {
            if let Some(slot) = slot {
                slot.acquire_owned().await.expect("open").forget();
            }
            if !io.may_launch() {
                return Err(exec::Error::new(
                    exec::ErrorKind::EnvironmentChanged,
                    "changed",
                ));
            }
            self.calls.fetch_add(1, Ordering::SeqCst);
            *self.environment.lock().expect("lock") = Some(request.environment().clone());
            let (bytes, code) = match run {
                Run::Exit(bytes, code) => (bytes, Some(code)),
                Run::Hang(bytes) => (bytes, None),
                Run::Uncleaned => {
                    *self.closed.lock().expect("lock") = io.closed_notice().cloned();
                    return Err(exec::Error::new(exec::ErrorKind::Cleanup, "still running"));
                }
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
    /// Runs like a command: writes to its spool, ends as told and, unless `lost`, publishes.
    Command(Command),
    /// Runs a process through the call's executor.
    Execute,
    /// Writes to its spool, then ignores cancellation for good.
    Deaf(Vec<u8>),
    /// Waits for a permit, then returns.
    Gate(Arc<Semaphore>),
    /// Takes this long, then returns.
    Take(Duration),
    /// Blocking work that ignores cancellation until a permit comes.
    Stuck(Arc<Semaphore>),
}

/// What a fake command does before it returns.
#[derive(Clone, Debug)]
pub(crate) struct Command {
    pub(crate) status: ToolStatus,
    /// Written at once.
    pub(crate) output: Vec<u8>,
    /// Waits for cancellation, then writes this last.
    pub(crate) last_words: Option<Vec<u8>>,
    /// Returns without publishing its spool.
    pub(crate) lost: bool,
}

async fn run_command(command: Command, context: &ToolContext<'_>) -> ToolOutcome {
    context.spool().append(command.output).await.expect("spool");
    if let Some(bytes) = command.last_words {
        context.cancellation().cancelled().await;
        context.spool().append(bytes).await.expect("spool");
    }
    let mut outcome = ToolOutcome::new(command.status, "command").with_exit_code(3);
    if !command.lost {
        let spooled = context.spool().publish().await.expect("publish");
        let blob = agent::BlobRef::try_new(spooled.digest(), spooled.size(), "text/plain");
        outcome = outcome.with_output(blob.expect("blob"));
        if spooled.truncated() {
            outcome = outcome.with_truncated_output();
        }
    }
    outcome
}

/// A registry tool with chosen effects.
pub(crate) struct FakeTool {
    descriptor: ToolDescriptor,
    act: Act,
    proposes: Option<agent::StructuredDiff>,
    pub(crate) invoked: AtomicUsize,
}

impl FakeTool {
    pub(crate) fn new(name: &str, effects: EffectSet, act: Act) -> Self {
        Self::with_deadline(name, effects, act, Duration::from_secs(30))
    }

    pub(crate) fn with_deadline(
        name: &str,
        effects: EffectSet,
        act: Act,
        deadline: Duration,
    ) -> Self {
        let descriptor = ToolDescriptor::try_new(
            ToolName::try_new(name).expect("name"),
            "a fake tool",
            "{\"type\":\"object\"}",
            effects,
            ToolDeadlines::try_new(deadline, Duration::from_secs(60)).expect("deadlines"),
            OutputKind::Text,
        )
        .expect("descriptor");
        Self {
            descriptor,
            act,
            proposes: None,
            invoked: AtomicUsize::new(0),
        }
    }

    /// Gives every approval of this tool `diff`.
    pub(crate) fn proposing(mut self, diff: agent::StructuredDiff) -> Self {
        self.proposes = Some(diff);
        self
    }
}

impl Tool for FakeTool {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.descriptor
    }

    fn prepare<'a>(
        &'a self,
        _ports: agent::ToolPorts<'a>,
        args: ToolArgs,
    ) -> BoxFuture<'a, Result<agent::Prepared, agent::Error>> {
        let diff = self.proposes.clone();
        Box::pin(std::future::ready(Ok(agent::Prepared { args, diff })))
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
                Act::Command(command) => Ok(run_command(command, &context).await),
                Act::Deaf(bytes) => {
                    context.spool().append(bytes).await.expect("spool");
                    context.progress().output(OutputStream::Stdout, b"deaf");
                    std::future::pending().await
                }
                Act::Execute => {
                    let operation = context.begin_operation(OperationKind::Process, "fake")?;
                    let line = exec::CommandLine::shell("true").expect("line");
                    let request = CommandRequest::new(line, WAIT).expect("request");
                    let token = context.cancellation().clone();
                    let io = ExecutionIo::new(context.spool(), context.progress(), token);
                    let root = context.workspace().root();
                    let result = context.executor().execute(root, request, io).await;
                    operation.finish(match &result {
                        Ok(_) => OperationEnd::Completed,
                        Err(error) if error.kind() == exec::ErrorKind::EnvironmentChanged => {
                            OperationEnd::Completed
                        }
                        Err(_) => OperationEnd::Failed,
                    });
                    let status = match result {
                        Ok(_) => ToolStatus::Ok,
                        Err(error) => ToolStatus::Error {
                            message: error.to_string(),
                        },
                    };
                    Ok(ToolOutcome::new(status, "executed"))
                }
                Act::Take(time) => {
                    tokio::time::sleep(time).await;
                    Ok(ToolOutcome::new(ToolStatus::Ok, "done"))
                }
                Act::Stuck(gate) => {
                    let operation = context.begin_operation(OperationKind::Blocking, "stuck")?;
                    let work = tokio::spawn(async move {
                        let _released = tokio::time::timeout(WAIT, gate.acquire()).await;
                        operation.finish(OperationEnd::Completed);
                    });
                    work.await.expect("stuck work");
                    Ok(ToolOutcome::new(ToolStatus::Ok, "done"))
                }
                Act::Gate(gate) => {
                    let _permit = gate.acquire().await.expect("gate open");
                    Ok(ToolOutcome::new(ToolStatus::Ok, "done"))
                }
            }
        })
    }
}
