//! A fake change tracker, executor and process tool, and the blobs-fs spool adapter the
//! binary composes.

use std::{
    path::Path,
    sync::{
        Arc,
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
use folder::{ChangeTracker, Changes, OperationControl, Snapshot, TrackRequest};
use id_base::ToolCallId;
use master_runtime::SessionSpoolsFactory;
use runtime_base::BlockingPool;
use session_runtime::{SessionSpool, SessionSpools, SpoolKey};
use tokio::sync::watch;

/// Sees no changes in any folder.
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

/// Writes `built` to the spool and live progress, waits for `gate`, then exits 0, or 1
/// for `false`.
pub(crate) struct FakeExecutor {
    pub(crate) gate: watch::Receiver<bool>,
}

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
        let mut gate = self.gate.clone();
        Box::pin(async move {
            io.spool().append(bytes.clone()).await?;
            io.progress().output(OutputStream::Stdout, &bytes);
            tokio::select! {
                _ = gate.wait_for(|open| *open) => {}
                () = io.cancellation().cancelled() => {}
            }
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

/// `x*40000` is that many `x`: a script's source is bounded below what it can build.
fn expanded(command: &str) -> String {
    match command
        .split_once('*')
        .and_then(|(text, count)| Some((text, count.parse().ok()?)))
    {
        Some((text, count)) => text.repeat(count),
        None => command.to_owned(),
    }
}

/// Fake delegated entry: each source line is one `run_command` child, all submitted at once.
#[derive(Debug)]
pub(crate) struct TestScript(ToolDescriptor);

impl TestScript {
    pub(crate) fn new() -> Self {
        Self(
            ToolDescriptor::try_new_delegated(
                ToolName::try_new("run_script").unwrap(),
                "runs a test script",
                r#"{"type":"object"}"#,
            )
            .unwrap(),
        )
    }
}

impl agent::DelegatedTool for TestScript {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.0
    }
    fn invoke<'a>(
        &'a self,
        context: agent::ScriptContext<'a>,
    ) -> BoxFuture<'a, Result<ToolOutcome, agent::Error>> {
        Box::pin(async move {
            let mut tickets = Vec::new();
            for (index, command) in context.source().as_str().lines().enumerate() {
                if let Some(title) = command.strip_prefix("plan:") {
                    let proposals = context.proposals().expect("a planning turn");
                    proposals.propose(title, "1. Do it.")?;
                    continue;
                }
                let command = expanded(command);
                let request = agent::SubCallRequest::new(
                    ToolName::try_new("run_command")?,
                    ToolArgs::try_new(format!("{{\"command\":\"{command}\"}}"))?,
                    None,
                    agent::CorrelationKey::new(u64::try_from(index).unwrap_or(u64::MAX)),
                );
                tickets.push(context.sub_calls().submit(request).await?);
            }
            let mut status = ToolStatus::Ok;
            for ticket in tickets {
                let outcome = ticket.outcome().await;
                if outcome.status() != agent::SubCallStatus::Ok {
                    status = ToolStatus::Error {
                        message: outcome.diagnostic().to_owned(),
                    };
                }
            }
            Ok(ToolOutcome::new(status, "script ended"))
        })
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
