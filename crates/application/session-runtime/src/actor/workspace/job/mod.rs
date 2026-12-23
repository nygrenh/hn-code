//! One command run for the user, in its child task.
use crate::prelude::*;

use std::{ffi::OsString, path::PathBuf, sync::Arc, time::Duration};

use agent::{Entry, OperationEnd, OperationKind, OperationRequest, OperationSupervisor};
use exec::{
    CommandExecutor, CommandLine, CommandRequest, CommandStatus, ExecutionIo, OutputProgress,
    OutputStream, RelativeDirectory,
};
use runtime_base::CancellationToken;
use session::{
    WorkspaceActionEnd,
    re_exports::{BlobRef, ItemId, MediaType},
};
use tokio::time::{Instant, timeout};
use work_queue::{ExecuteCommand, FailureClass};

use crate::{SessionSpools, SpoolKey, live::Live, port::SpoolHandle, ports::TEXT_MEDIA_TYPE};

/// How a command ended, before it is recorded.
#[derive(Debug)]
pub(in crate::actor) struct JobReport {
    pub(in crate::actor) end: WorkspaceActionEnd,
    pub(in crate::actor) exit_code: Option<i32>,
    pub(in crate::actor) output: Option<BlobRef>,
    pub(in crate::actor) preview: String,
    pub(in crate::actor) duration: Duration,
}

impl JobReport {
    fn ended(end: WorkspaceActionEnd, started: Instant) -> Self {
        Self {
            end,
            exit_code: None,
            output: None,
            preview: String::new(),
            duration: started.elapsed(),
        }
    }

    fn failed(class: FailureClass, message: &str, started: Instant) -> Self {
        let mut report = Self::ended(WorkspaceActionEnd::Failed { class }, started);
        message.clone_into(&mut report.preview);
        report
    }
}

/// What the job runs with; moved into its task.
pub(in crate::actor) struct Job {
    pub(in crate::actor) item: ItemId,
    pub(in crate::actor) command: ExecuteCommand,
    /// The project folder.
    pub(in crate::actor) folder: PathBuf,
    pub(in crate::actor) executor: Arc<dyn CommandExecutor>,
    pub(in crate::actor) operations: crate::PhysicalOperations,
    pub(in crate::actor) guard: Arc<crate::project_folder::FolderGuard>,
    pub(in crate::actor) spools: Arc<dyn SessionSpools>,
    pub(in crate::actor) live: Arc<Live>,
    pub(in crate::actor) store_deadline: Duration,
}

/// Live output of a command, keyed by the item.
struct LiveProgress {
    live: Arc<Live>,
    key: SpoolKey,
}

impl OutputProgress for LiveProgress {
    fn output(&self, stream: OutputStream, chunk: &[u8]) {
        self.live.output_appended(self.key, stream, chunk);
    }
}

impl Job {
    /// Runs to a report; never fails: every failure is an outcome.
    pub(in crate::actor) async fn run(self, cancel: CancellationToken) -> JobReport {
        let started = Instant::now();
        match self.execute(&cancel, started).await {
            Ok(report) => report,
            Err(_) if cancel.is_cancelled() => {
                JobReport::ended(WorkspaceActionEnd::Stopped, started)
            }
            Err(error) => {
                JobReport::failed(FailureClass::WorkspaceError, &error.to_string(), started)
            }
        }
    }

    async fn execute(
        &self,
        cancel: &CancellationToken,
        started: Instant,
    ) -> Result<JobReport, Error> {
        let request = request(&self.command)?;
        let key = SpoolKey::from(self.item);
        let spool = timeout(self.store_deadline, self.spools.open(key))
            .await
            .map_err(|_elapsed| Error::timeout())??;
        let handle = SpoolHandle(Arc::clone(&spool));
        let progress = LiveProgress {
            live: Arc::clone(&self.live),
            key,
        };
        let mut io = ExecutionIo::new(&handle, &progress, cancel.child());
        if let Some(closed) = self.operations.closed_notice(key.as_tool_call()) {
            io = io.with_closed_notice(closed);
        }
        let deadline = started
            .into_std()
            .checked_add(Duration::from_millis(u64::from(
                self.command.timeout.as_millis(),
            )))
            .ok_or_else(|| session_runtime_err!(Workspace, "command deadline is invalid"))?;
        let operation = self
            .operations
            .begin_owned(
                OperationRequest {
                    call_id: key.as_tool_call(),
                    kind: OperationKind::Process,
                    task: "workspace-command",
                    cancellation: cancel.clone(),
                    deadline,
                },
                Some(Arc::clone(&self.guard)),
                Some(Arc::clone(&spool)),
            )
            .map_err(|source| {
                session_runtime_err!(Workspace, "command ownership failed", source)
            })?;
        if operation.enter() != Entry::Proceed {
            operation.finish(OperationEnd::Completed);
            return Err(session_runtime_err!(
                Workspace,
                "command cancelled before start"
            ));
        }
        let result = self.executor.execute(&self.folder, request, io).await;
        operation.finish(if result.is_ok() {
            OperationEnd::Completed
        } else {
            OperationEnd::Failed
        });
        let result = result
            .map_err(|source| session_runtime_err!(Workspace, "command did not run", source))?;
        let (end, exit_code) = match result.status() {
            CommandStatus::Exited { code: 0 } => (WorkspaceActionEnd::Succeeded, Some(0)),
            CommandStatus::Exited { code } => (failed(), Some(code)),
            CommandStatus::Cancelled { .. } => (WorkspaceActionEnd::Stopped, None),
            CommandStatus::Signaled { .. } | CommandStatus::TimedOut { .. } => (failed(), None),
        };
        let output = result.output().blob().map(blob_ref).transpose()?;
        Ok(JobReport {
            end,
            exit_code,
            output,
            preview: String::from_utf8_lossy(result.output().preview()).into_owned(),
            duration: started.elapsed(),
        })
    }
}

const fn failed() -> WorkspaceActionEnd {
    WorkspaceActionEnd::Failed {
        class: FailureClass::WorkspaceError,
    }
}

fn request(command: &ExecuteCommand) -> Result<CommandRequest, Error> {
    let invalid =
        |source: exec::Error| session_runtime_err!(Workspace, "command is invalid", source);
    let (program, arguments) = command
        .argv
        .as_slice()
        .split_first()
        .ok_or_else(|| session_runtime_err!(Workspace, "command is empty"))?;
    let arguments = arguments.iter().map(OsString::from).collect();
    let line = CommandLine::argv(program, arguments).map_err(invalid)?;
    let timeout = Duration::from_millis(u64::from(command.timeout.as_millis()));
    let mut request = CommandRequest::new(line, timeout).map_err(invalid)?;
    if !command.cwd.as_str().is_empty() {
        request =
            request.with_directory(RelativeDirectory::new(command.cwd.as_str()).map_err(invalid)?);
    }
    Ok(request)
}

fn blob_ref(spooled: exec::SpooledOutput) -> Result<BlobRef, Error> {
    let media_type = MediaType::new(TEXT_MEDIA_TYPE)
        .map_err(|source| session_runtime_err!(Internal, "invalid media type", source))?;
    Ok(BlobRef {
        digest: spooled.digest(),
        size: spooled.size(),
        media_type,
    })
}
