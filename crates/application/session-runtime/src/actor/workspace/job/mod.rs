//! One workspace item's work, in its child task: prepare, then Execute, Commit or Apply.
use crate::prelude::*;

use std::{ffi::OsString, sync::Arc, time::Duration};

use exec::{
    CommandExecutor, CommandLine, CommandRequest, CommandStatus, ExecutionIo, OutputProgress,
    OutputStream, RelativeDirectory,
};
use runtime_base::CancellationToken;
use session::{
    WorkspaceActionEnd,
    re_exports::{BlobRef, GitRev, ItemId, MediaType},
};
use tokio::time::{Instant, timeout};
use work_queue::{ApplyTarget, ExecuteCommand, FailureClass, ResourceRequest, WorkspacePayload};
use worktree::{
    ApplyOutcome, ApplyRequest, BranchName, CommitMessage, OperationControl, Revision,
    RevisionTarget,
};

use crate::{
    SessionSpools, SpoolKey,
    live::Live,
    port::SpoolHandle,
    ports::TEXT_MEDIA_TYPE,
    workspace::{WorkspaceCtx, busy},
};

/// How a workspace item's work ended, before it is recorded.
#[derive(Debug)]
pub(in crate::actor) struct JobReport {
    pub(in crate::actor) end: WorkspaceActionEnd,
    pub(in crate::actor) exit_code: Option<i32>,
    pub(in crate::actor) revision_before: Option<GitRev>,
    pub(in crate::actor) revision_after: Option<GitRev>,
    pub(in crate::actor) output: Option<BlobRef>,
    pub(in crate::actor) preview: String,
    pub(in crate::actor) duration: Duration,
}

impl JobReport {
    fn ended(end: WorkspaceActionEnd, started: Instant) -> Self {
        Self {
            end,
            exit_code: None,
            revision_before: None,
            revision_after: None,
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
    pub(in crate::actor) payload: WorkspacePayload,
    pub(in crate::actor) ctx: WorkspaceCtx,
    pub(in crate::actor) executor: Arc<dyn CommandExecutor>,
    pub(in crate::actor) spools: Arc<dyn SessionSpools>,
    pub(in crate::actor) live: Arc<Live>,
    pub(in crate::actor) store_deadline: Duration,
}

/// Live output of an `Execute`, keyed by the item.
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
        if let Err(error) = self.ctx.prepare(self.item, &cancel).await {
            let class = match error.kind() {
                ErrorKind::WorkspaceBusy => FailureClass::WorkspaceBusy,
                _ => FailureClass::WorkspaceError,
            };
            return JobReport::failed(class, "workspace preparation failed", started);
        }
        let report = match &self.payload {
            WorkspacePayload::Execute(command) => self.execute(command, &cancel, started).await,
            WorkspacePayload::Commit { message } => {
                self.commit(message.as_str(), &cancel, started).await
            }
            WorkspacePayload::Apply { target, .. } => self.apply(target, &cancel, started).await,
        };
        match report {
            Ok(report) => report,
            Err(_) if cancel.is_cancelled() => {
                JobReport::ended(WorkspaceActionEnd::Stopped, started)
            }
            Err(error) => {
                let class = match error.kind() {
                    ErrorKind::WorkspaceBusy => FailureClass::WorkspaceBusy,
                    _ => FailureClass::WorkspaceError,
                };
                JobReport::failed(class, &error.to_string(), started)
            }
        }
    }

    async fn execute(
        &self,
        command: &ExecuteCommand,
        cancel: &CancellationToken,
        started: Instant,
    ) -> Result<JobReport, Error> {
        let request = request(command)?;
        let key = SpoolKey::from(self.item);
        let spool = timeout(self.store_deadline, self.spools.open(key))
            .await
            .map_err(|_elapsed| Error::timeout())??;
        let handle = SpoolHandle(Arc::clone(&spool));
        let progress = LiveProgress {
            live: Arc::clone(&self.live),
            key,
        };
        let io = ExecutionIo::new(&handle, &progress, cancel.child());
        let root = self.ctx.project.worktree.as_path();
        let result = self
            .executor
            .execute(root, request, io)
            .await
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
            revision_before: None,
            revision_after: None,
            output,
            preview: String::from_utf8_lossy(result.output().preview()).into_owned(),
            duration: started.elapsed(),
        })
    }

    async fn commit(
        &self,
        message: &str,
        cancel: &CancellationToken,
        started: Instant,
    ) -> Result<JobReport, Error> {
        let control = self.control(cancel)?;
        let worktree = &self.ctx.project.worktree;
        let target = RevisionTarget::WorktreeHead(worktree.clone());
        let before = self.ctx.workspace.revision(&target, &control).await;
        let message = CommitMessage::new(message).map_err(workspace)?;
        let outcome = self
            .ctx
            .workspace
            .commit(worktree, &message, &control)
            .await
            .map_err(workspace)?;
        let mut report = JobReport::ended(WorkspaceActionEnd::Succeeded, started);
        report.revision_before = before.ok().as_ref().map(git_rev).transpose()?;
        report.revision_after = Some(git_rev(outcome.head())?);
        Ok(report)
    }

    async fn apply(
        &self,
        target: &ApplyTarget,
        cancel: &CancellationToken,
        started: Instant,
    ) -> Result<JobReport, Error> {
        let project = &self.ctx.project;
        let branch = match target {
            ApplyTarget::DefaultBranch => project.default_branch.clone(),
            ApplyTarget::Branch(name) => BranchName::new(name.as_str()).map_err(workspace)?,
        };
        let control = self.control(cancel)?;
        let head = RevisionTarget::WorktreeHead(project.worktree.clone());
        let revision = self
            .ctx
            .workspace
            .revision(&head, &control)
            .await
            .map_err(workspace)?;
        let request = ApplyRequest::new(project.repository.clone(), branch, revision);
        let repo = ResourceRequest::repo(project.project_id);
        let _repo = timeout(self.ctx.resource_wait, self.ctx.resources.acquire(repo))
            .await
            .map_err(|_elapsed| busy())??;
        let outcome = self
            .ctx
            .workspace
            .apply(&request, &control)
            .await
            .map_err(workspace)?;
        let (from, to) = match &outcome {
            ApplyOutcome::FastForwarded { from, to } => (from, to),
            ApplyOutcome::AlreadyApplied { head } => (head, head),
        };
        let mut report = JobReport::ended(WorkspaceActionEnd::Succeeded, started);
        report.revision_before = Some(git_rev(from)?);
        report.revision_after = Some(git_rev(to)?);
        Ok(report)
    }

    fn control(&self, cancel: &CancellationToken) -> Result<OperationControl, Error> {
        OperationControl::with_timeout(self.ctx.op_deadline, cancel.child()).map_err(workspace)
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

fn git_rev(revision: &Revision) -> Result<GitRev, Error> {
    GitRev::new(revision.as_str())
        .map_err(|source| session_runtime_err!(Workspace, "revision is invalid", source))
}

fn workspace(source: worktree::Error) -> Error {
    session_runtime_err!(Workspace, "workspace operation failed", source)
}
