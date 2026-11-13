//! Tokio local command adapter and platform-neutral local composition service.
#![forbid(unsafe_code)]

use base::BoxFuture;
use blobs::{BlobDigest, BlobStore, PutExpect};
use exec::{
    Cancellation, CaptureStatus, CapturedOutput, CommandExecutor, CommandRequest, CommandResult,
    CommandStatus,
};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use time_base::Timestamp;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::Semaphore,
};
use worktree::{OperationControl, Worktree, WorktreeManager, WorktreeRequest};

error_base::define_error!(
    Error,
    ErrorKind,
    exec_local_err {
        InvalidConfiguration,
        ResourceLimit,
        Spawn,
        Io,
        Cleanup,
        Worktree,
        Blob,
        Internal
    }
);

#[derive(Clone, Debug)]
/// Bounded Tokio-backed local command executor.
pub struct LocalExecutor {
    permits: Arc<Semaphore>,
    max_timeout: Duration,
}
impl LocalExecutor {
    /// Creates an executor with a five-minute configuration deadline.
    ///
    /// # Errors
    /// Returns [`ErrorKind::InvalidConfiguration`] when concurrency is zero.
    ///
    /// # Panics
    /// This constructor does not panic.
    pub fn new(max_concurrent: usize) -> Result<Self, Error> {
        Self::with_limits(max_concurrent, Duration::from_secs(300))
    }

    /// Creates an executor with explicit concurrency and deadline caps.
    ///
    /// # Errors
    /// Returns [`ErrorKind::InvalidConfiguration`] when either limit is zero.
    ///
    /// # Panics
    /// This constructor does not panic for duration or concurrency values.
    pub fn with_limits(max_concurrent: usize, max_timeout: Duration) -> Result<Self, Error> {
        if max_concurrent == 0 || max_timeout.is_zero() {
            return Err(exec_local_err!(
                InvalidConfiguration,
                "execution limits must be positive"
            ));
        }
        Ok(Self {
            permits: Arc::new(Semaphore::new(max_concurrent)),
            max_timeout,
        })
    }
}

impl CommandExecutor for LocalExecutor {
    type Error = Error;
    fn execute<'a>(
        &'a self,
        root: &'a Path,
        request: CommandRequest,
        cancellation: Cancellation,
    ) -> BoxFuture<'a, Result<CommandResult, Error>> {
        Box::pin(async move {
            let deadline = tokio::time::sleep(request.timeout().min(self.max_timeout));
            tokio::pin!(deadline);
            let acquire = self.permits.acquire();
            tokio::pin!(acquire);
            let _permit = loop {
                tokio::select! {
                    permit = &mut acquire => break permit.map_err(|error| exec_local_err!(ResourceLimit, "execution service is closed", error,))?,
                    () = &mut deadline => return empty_result(CommandStatus::TimedOut),
                    () = tokio::time::sleep(Duration::from_millis(10)) => {
                        if cancellation.is_cancelled() { return empty_result(CommandStatus::Cancelled); }
                    }
                }
            };
            if cancellation.is_cancelled() {
                return empty_result(CommandStatus::Cancelled);
            }
            let directory = request.directory().map_or_else(
                || root.to_path_buf(),
                |relative| root.join(relative.as_path()),
            );
            let canonical_root = tokio::fs::canonicalize(root).await.map_err(io_error)?;
            let canonical_directory = tokio::fs::canonicalize(&directory)
                .await
                .map_err(io_error)?;
            if !canonical_directory.starts_with(&canonical_root) {
                return Err(exec_local_err!(
                    Io,
                    "working directory escapes execution root"
                ));
            }
            let mut command = Command::new(request.program());
            command
                .args(request.arguments())
                .current_dir(canonical_directory)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            if request.clears_environment() {
                command.env_clear();
            }
            command.envs(request.environment());
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                command.as_std_mut().process_group(0);
            }
            let started_at = now()?;
            let mut child = command
                .spawn()
                .map_err(|error| exec_local_err!(Spawn, "failed to start command", error,))?;
            let process_group = child.id();
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| exec_local_err!(Internal, "command stdout pipe is unavailable"))?;
            let stderr = child
                .stderr
                .take()
                .ok_or_else(|| exec_local_err!(Internal, "command stderr pipe is unavailable"))?;
            let capture = capture_outputs(stdout, stderr, request.output_limit());
            tokio::pin!(capture);
            let mut captured = None;
            let mut direct_status: Option<std::process::ExitStatus> = None;
            let status = loop {
                if let (Some(status), true) = (direct_status, captured.is_some()) {
                    #[cfg(unix)]
                    terminate_remaining_process_group(process_group).await?;
                    break CommandStatus::Exited {
                        code: status.code(),
                    };
                }
                tokio::select! {
                    result = child.wait(), if direct_status.is_none() => {
                        direct_status = Some(result.map_err(io_error)?);
                    },
                    () = &mut deadline => {
                        terminate_and_drain(&mut child, process_group, direct_status.is_some()).await?;
                        captured = Some(drain_capture(&mut capture).await?);
                        break CommandStatus::TimedOut;
                    },
                    () = tokio::time::sleep(Duration::from_millis(10)) => {
                        if cancellation.is_cancelled() {
                            terminate_and_drain(&mut child, process_group, direct_status.is_some()).await?;
                            captured = Some(drain_capture(&mut capture).await?);
                            break CommandStatus::Cancelled;
                        }
                    },
                    result = &mut capture, if captured.is_none() => {
                        captured = Some(result?);
                    }
                }
            };
            let (stdout, stderr, stdout_truncated, stderr_truncated) = captured
                .ok_or_else(|| exec_local_err!(Internal, "command output was not drained"))?;
            CommandResult::new(
                status,
                CapturedOutput::new(
                    stdout,
                    if stdout_truncated {
                        CaptureStatus::Truncated
                    } else {
                        CaptureStatus::Complete
                    },
                ),
                CapturedOutput::new(
                    stderr,
                    if stderr_truncated {
                        CaptureStatus::Truncated
                    } else {
                        CaptureStatus::Complete
                    },
                ),
                started_at,
                now()?,
            )
            .map_err(|error| exec_local_err!(Internal, "command result is invalid", error,))
        })
    }
}

async fn capture_outputs(
    stdout: tokio::process::ChildStdout,
    stderr: tokio::process::ChildStderr,
    limit: usize,
) -> Result<(Vec<u8>, Vec<u8>, bool, bool), Error> {
    async fn read<R: tokio::io::AsyncRead + Unpin>(
        reader: R,
        limit: usize,
    ) -> Result<(Vec<u8>, bool), Error> {
        let mut bytes = Vec::with_capacity(limit.min(8192));
        reader
            .take(u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1))
            .read_to_end(&mut bytes)
            .await
            .map_err(io_error)?;
        let truncated = bytes.len() > limit;
        bytes.truncate(limit);
        Ok((bytes, truncated))
    }
    let (stdout, stderr) = tokio::join!(read(stdout, limit), read(stderr, limit));
    let (stdout, stdout_truncated) = stdout?;
    let (stderr, stderr_truncated) = stderr?;
    Ok((stdout, stderr, stdout_truncated, stderr_truncated))
}

async fn drain_capture<F>(
    capture: &mut std::pin::Pin<&mut F>,
) -> Result<(Vec<u8>, Vec<u8>, bool, bool), Error>
where
    F: std::future::Future<Output = Result<(Vec<u8>, Vec<u8>, bool, bool), Error>>,
{
    tokio::time::timeout(Duration::from_secs(2), capture)
        .await
        .map_err(|error| exec_local_err!(Cleanup, "timed out draining command output", error,))?
}

async fn terminate_and_drain(
    child: &mut Child,
    process_group: Option<u32>,
    direct_exited: bool,
) -> Result<(), Error> {
    #[cfg(unix)]
    if let Some(id) = process_group {
        signal_process_group(id).await?;
    }
    if !direct_exited {
        child
            .start_kill()
            .map_err(|error| exec_local_err!(Cleanup, "failed to terminate command", error,))?;
        child
            .wait()
            .await
            .map_err(|error| exec_local_err!(Cleanup, "failed to drain command", error,))?;
    }
    Ok(())
}

#[cfg(unix)]
async fn signal_process_group(id: u32) -> Result<(), Error> {
    let status = run_kill(id, "-KILL").await?;
    if !status.success() {
        let source = std::io::Error::other(format!("kill exited with {status}"));
        return Err(exec_local_err!(
            Cleanup,
            "command process-group signal failed",
            source,
        ));
    }
    tokio::time::sleep(Duration::from_millis(10)).await;
    Ok(())
}

#[cfg(unix)]
async fn terminate_remaining_process_group(process_group: Option<u32>) -> Result<(), Error> {
    if let Some(id) = process_group
        && run_kill(id, "-0").await?.success()
    {
        signal_process_group(id).await?;
    }
    Ok(())
}

#[cfg(unix)]
async fn run_kill(id: u32, signal: &str) -> Result<std::process::ExitStatus, Error> {
    let group = format!("-{id}");
    #[cfg(target_os = "linux")]
    let kill = "/bin/kill";
    #[cfg(not(target_os = "linux"))]
    let kill = "kill";
    let status = Command::new(kill)
        .args([signal, "--", &group])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .status()
        .await
        .map_err(|error| {
            exec_local_err!(Cleanup, "failed to signal command process group", error,)
        })?;
    Ok(status)
}

fn empty_result(status: CommandStatus) -> Result<CommandResult, Error> {
    let now = now()?;
    CommandResult::new(
        status,
        CapturedOutput::new(Vec::new(), CaptureStatus::Complete),
        CapturedOutput::new(Vec::new(), CaptureStatus::Complete),
        now,
        now,
    )
    .map_err(|error| exec_local_err!(Internal, "empty command result is invalid", error,))
}
fn io_error(error: std::io::Error) -> Error {
    exec_local_err!(Io, "local execution I/O failed", error,)
}

#[derive(Clone, Debug, Eq, PartialEq)]
/// Command result together with its isolated worktree and optional output artifacts.
pub struct ExecutionArtifacts {
    worktree: Worktree,
    result: CommandResult,
    stdout_blob: Option<BlobDigest>,
    stderr_blob: Option<BlobDigest>,
}

impl ExecutionArtifacts {
    /// Returns the isolated worktree retained for inspection or explicit cleanup.
    pub const fn worktree(&self) -> &Worktree {
        &self.worktree
    }
    /// Returns the terminal command result.
    pub const fn result(&self) -> &CommandResult {
        &self.result
    }
    /// Returns the standard-output artifact identity when retained output exceeded the inline limit.
    pub const fn stdout_blob(&self) -> Option<BlobDigest> {
        self.stdout_blob
    }
    /// Returns the standard-error artifact identity when retained output exceeded the inline limit.
    pub const fn stderr_blob(&self) -> Option<BlobDigest> {
        self.stderr_blob
    }
    /// Consumes the value into its worktree, result, and optional stream artifact identities.
    pub fn into_parts(
        self,
    ) -> (
        Worktree,
        CommandResult,
        Option<BlobDigest>,
        Option<BlobDigest>,
    ) {
        (
            self.worktree,
            self.result,
            self.stdout_blob,
            self.stderr_blob,
        )
    }
}

#[derive(Debug)]
/// Composition root for a worktree, executor, and blob-store vertical slice.
pub struct LocalExecutionService<E, W, B> {
    executor: E,
    worktrees: W,
    blobs: B,
    inline_limit: usize,
    blob_limit: usize,
    scratch_dir: PathBuf,
    scratch_instance: u64,
    scratch_counter: Arc<AtomicU64>,
}

static NEXT_SCRATCH_INSTANCE: AtomicU64 = AtomicU64::new(0);

impl<E, W, B> LocalExecutionService<E, W, B> {
    /// Creates a service with inline and persisted artifact bounds.
    ///
    /// # Errors
    /// Returns [`ErrorKind::InvalidConfiguration`] for zero inline capacity or when the blob
    /// capacity is smaller than the inline capacity.
    /// Overflowing output is staged as a file in `scratch_dir` before `put_file`.
    ///
    /// # Panics
    /// This constructor does not panic for capacity values.
    pub fn new(
        executor: E,
        worktrees: W,
        blobs: B,
        inline_limit: usize,
        blob_limit: usize,
        scratch_dir: impl Into<PathBuf>,
    ) -> Result<Self, Error> {
        if inline_limit == 0 || blob_limit < inline_limit {
            return Err(exec_local_err!(
                InvalidConfiguration,
                "execution artifact limits are invalid"
            ));
        }
        Ok(Self {
            executor,
            worktrees,
            blobs,
            inline_limit,
            blob_limit,
            scratch_dir: scratch_dir.into(),
            scratch_instance: NEXT_SCRATCH_INSTANCE.fetch_add(1, Ordering::Relaxed),
            scratch_counter: Arc::new(AtomicU64::new(0)),
        })
    }
}
impl<E, W, B> LocalExecutionService<E, W, B>
where
    E: CommandExecutor<Error = Error>,
    W: WorktreeManager,
    B: BlobStore,
{
    /// Creates a worktree, runs one command, and stores captured streams above the inline limit.
    ///
    /// # Errors
    /// Returns semantic worktree, command, size, or blob-storage errors with their source chain.
    /// Worktree creation commits before execution begins; a later failure leaves that worktree for
    /// explicit inspection and cleanup. Blob publication is per stream and is not transactional
    /// across both streams.
    ///
    /// # Cancellation
    /// The cancellation signal and the effective request/configuration deadline terminate and
    /// drain a started child. Cancellation before command start creates no process. Dropping this
    /// future requests process termination through the adapter, but callers requiring confirmed
    /// cleanup must await a terminal result. Filesystem and Git operations may already have
    /// completed when cancellation is observed. No task is detached.
    ///
    /// # Panics
    /// This operation does not panic for command, storage, Git, timeout, or cancellation failures.
    pub async fn create_and_execute(
        &self,
        worktree_request: WorktreeRequest,
        worktree_control: OperationControl,
        command: CommandRequest,
        cancellation: Cancellation,
    ) -> Result<ExecutionArtifacts, Error> {
        let worktree = self
            .worktrees
            .create(worktree_request, worktree_control)
            .await
            .map_err(|error| {
                exec_local_err!(Worktree, "failed to create execution worktree", error,)
            })?;
        let result = self
            .executor
            .execute(worktree.path(), command, cancellation)
            .await
            .map_err(translate_command_error)?;
        let stdout_blob = self.store_if_large(result.stdout()).await?;
        let stderr_blob = self.store_if_large(result.stderr()).await?;
        Ok(ExecutionArtifacts {
            worktree,
            result,
            stdout_blob,
            stderr_blob,
        })
    }
    async fn store_if_large(&self, bytes: &[u8]) -> Result<Option<BlobDigest>, Error> {
        if bytes.len() <= self.inline_limit {
            return Ok(None);
        }
        let (path, mut staged) = loop {
            let path = self.scratch_dir.join(format!(
                "output-{}-{}-{}.tmp",
                std::process::id(),
                self.scratch_instance,
                self.scratch_counter.fetch_add(1, Ordering::Relaxed)
            ));
            match tokio::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .await
            {
                Ok(staged) => break (path, staged),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(exec_local_err!(Io, "failed to stage command output", error,));
                }
            }
        };
        if let Err(error) = staged.write_all(bytes).await {
            drop(staged);
            drop(remove_staged_file(&path).await);
            return Err(exec_local_err!(Io, "failed to stage command output", error,));
        }
        drop(staged);

        let limit = u64::try_from(self.blob_limit).unwrap_or(u64::MAX);
        let stored = self
            .blobs
            .put_file(path.clone(), PutExpect::up_to(limit))
            .await
            .map(|info| Some(info.digest()))
            .map_err(|error| exec_local_err!(Blob, "failed to store command output", error,));
        let removed = remove_staged_file(&path).await;
        match (stored, removed) {
            (Ok(digest), Ok(())) => Ok(digest),
            (Err(publication), Ok(())) => Err(publication),
            (Err(publication), Err(cleanup)) => {
                Err(publication_and_cleanup_error(publication, cleanup))
            }
            (Ok(_), Err(error)) => Err(error),
        }
    }
}

fn translate_command_error(error: Error) -> Error {
    match error.kind().clone() {
        ErrorKind::InvalidConfiguration => error_base::translate(
            error,
            ErrorKind::InvalidConfiguration,
            "command execution failed",
        ),
        ErrorKind::ResourceLimit => {
            error_base::translate(error, ErrorKind::ResourceLimit, "command execution failed")
        }
        ErrorKind::Spawn => {
            error_base::translate(error, ErrorKind::Spawn, "command execution failed")
        }
        ErrorKind::Io => error_base::translate(error, ErrorKind::Io, "command execution failed"),
        ErrorKind::Cleanup => {
            error_base::translate(error, ErrorKind::Cleanup, "command execution failed")
        }
        ErrorKind::Worktree => {
            error_base::translate(error, ErrorKind::Worktree, "command execution failed")
        }
        ErrorKind::Blob => {
            error_base::translate(error, ErrorKind::Blob, "command execution failed")
        }
        ErrorKind::Internal => {
            error_base::translate(error, ErrorKind::Internal, "command execution failed")
        }
    }
}

fn publication_and_cleanup_error(publication: Error, cleanup: Error) -> Error {
    exec_local_err!(
        Blob,
        format!("failed to store command output; failed to remove staged output: {cleanup}"),
        publication,
    )
}

async fn remove_staged_file(path: &Path) -> Result<(), Error> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(exec_local_err!(
            Cleanup,
            "failed to remove staged output",
            error,
        )),
    }
}

fn _assert_send_sync<T: Send + Sync>() {}
const _: fn() = _assert_send_sync::<LocalExecutor>;

pub mod prelude;

pub mod re_exports;

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use blobs_fs::{FileBlobStore, FsLimits};
    use runtime_base::{BlockingPool, BlockingPoolLimits};
    use std::{
        ffi::OsString,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    use worktree::BranchName;
    use worktree_git::GitWorktreeManager;

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!(
                "tau-exec-test-{}-{}",
                std::process::id(),
                TEST_COUNTER.fetch_add(1, Ordering::Relaxed)
            )))
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _cleanup = std::fs::remove_dir_all(&self.0);
        }
    }

    async fn git(directory: &Path, arguments: &[&str]) {
        let status = Command::new("git")
            .current_dir(directory)
            .args(arguments)
            .env("GIT_TERMINAL_PROMPT", "0")
            .status()
            .await
            .expect("git starts");
        assert!(status.success(), "git fixture command failed");
    }

    #[tokio::test]
    async fn executes_argv_and_bounds_each_stream() {
        let executor = LocalExecutor::new(1).expect("valid fixture");
        let request = CommandRequest::new(
            "/usr/bin/printf",
            vec![OsString::from("abcdef")],
            Duration::from_secs(2),
            3,
        )
        .expect("valid request");
        let result = executor
            .execute(Path::new("/tmp"), request, Cancellation::default())
            .await
            .expect("command succeeds");
        assert_eq!(result.status(), CommandStatus::Exited { code: Some(0) });
        assert_eq!(result.stdout(), b"abc");
        assert!(result.stdout_truncated());
    }

    #[tokio::test]
    async fn timeout_terminates_process_group_and_drains_output() {
        let executor = LocalExecutor::new(1).expect("valid fixture");
        let request = CommandRequest::new(
            "/bin/sh",
            vec![
                OsString::from("-c"),
                OsString::from("sleep 30 & echo $!; wait"),
            ],
            Duration::from_millis(100),
            128,
        )
        .expect("valid request");
        let result = executor
            .execute(Path::new("/tmp"), request, Cancellation::default())
            .await
            .expect("timeout is a result");
        assert_eq!(result.status(), CommandStatus::TimedOut);
        let pid = String::from_utf8(result.stdout().to_vec())
            .expect("pid output is UTF-8")
            .trim()
            .parse::<u32>()
            .expect("pid parses");
        let status = std::fs::read_to_string(PathBuf::from(format!("/proc/{pid}/stat")));
        if let Ok(status) = status {
            let state = status.split_whitespace().nth(2).expect("proc state exists");
            assert_eq!(state, "Z", "descendant must not be running after return");
        }
    }

    #[tokio::test]
    async fn parent_exit_does_not_escape_descendant_pipe_supervision() {
        let executor = LocalExecutor::new(1).expect("valid fixture");
        let request = CommandRequest::new(
            "/bin/sh",
            vec![
                OsString::from("-c"),
                OsString::from("sleep 30 & echo $!; exit 0"),
            ],
            Duration::from_millis(100),
            128,
        )
        .expect("valid request");
        let result = executor
            .execute(Path::new("/tmp"), request, Cancellation::default())
            .await
            .expect("descendant timeout is a result");
        assert_eq!(result.status(), CommandStatus::TimedOut);
        let pid = String::from_utf8(result.stdout().to_vec())
            .expect("pid output is UTF-8")
            .trim()
            .parse::<u32>()
            .expect("pid parses");
        let status = std::fs::read_to_string(PathBuf::from(format!("/proc/{pid}/stat")));
        if let Ok(status) = status {
            assert_eq!(status.split_whitespace().nth(2), Some("Z"));
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn in_flight_cancellation_terminates_process_group() {
        let executor = Arc::new(LocalExecutor::new(1).expect("valid fixture"));
        let request = CommandRequest::new(
            "/bin/sh",
            vec![OsString::from("-c"), OsString::from("sleep 30 & wait")],
            Duration::from_secs(30),
            16,
        )
        .expect("valid request");
        let cancellation = Cancellation::default();
        let task_executor = Arc::clone(&executor);
        let task_cancellation = cancellation.clone();
        let task = tokio::spawn(async move {
            task_executor
                .execute(Path::new("/tmp"), request, task_cancellation)
                .await
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancellation.cancel();
        let result = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("in-flight cancellation should finish")
            .expect("execution task should join")
            .expect("cancellation is a result");
        assert_eq!(result.status(), CommandStatus::Cancelled);
    }

    #[tokio::test]
    async fn explicit_cancellation_is_terminal() {
        let executor = LocalExecutor::new(1).expect("valid fixture");
        let request = CommandRequest::new(
            "/bin/sleep",
            vec![OsString::from("30")],
            Duration::from_secs(2),
            16,
        )
        .expect("valid request");
        let cancellation = Cancellation::default();
        cancellation.cancel();
        let result = executor
            .execute(Path::new("/tmp"), request, cancellation)
            .await
            .expect("cancel is a result");
        assert_eq!(result.status(), CommandStatus::Cancelled);
    }

    #[tokio::test]
    async fn composes_worktree_execution_and_oversized_artifact_storage() {
        let fixture = Fixture::new();
        let repository = fixture.0.join("repository");
        tokio::fs::create_dir_all(&repository)
            .await
            .expect("create repository");
        git(&repository, &["init", "-q"]).await;
        git(&repository, &["config", "user.name", "Tau Test"]).await;
        git(
            &repository,
            &["config", "user.email", "tau@example.invalid"],
        )
        .await;
        tokio::fs::write(repository.join("README"), b"fixture")
            .await
            .expect("write fixture");
        git(&repository, &["add", "README"]).await;
        git(&repository, &["commit", "-qm", "fixture"]).await;
        let worktree_path = fixture.0.join("worktree");
        let request = WorktreeRequest::new(
            &repository,
            &worktree_path,
            BranchName::new("tau/execution-e2e").expect("branch"),
            "HEAD",
        )
        .expect("worktree request");
        let command = CommandRequest::new(
            "/usr/bin/printf",
            vec![OsString::from("artifact")],
            Duration::from_secs(2),
            16,
        )
        .expect("command request");
        let worktrees = GitWorktreeManager::default();
        let blobs = FileBlobStore::new(
            fixture.0.join("session"),
            BlockingPool::new(BlockingPoolLimits::DEFAULT),
            FsLimits::DEFAULT,
        )
        .expect("blob store");
        tokio::fs::create_dir_all(fixture.0.join("scratch"))
            .await
            .expect("scratch dir");
        let service = LocalExecutionService::new(
            LocalExecutor::new(1).expect("executor"),
            worktrees.clone(),
            blobs.clone(),
            3,
            16,
            fixture.0.join("scratch"),
        )
        .expect("service");
        let artifacts = service
            .create_and_execute(
                request,
                OperationControl::new(Duration::from_secs(2)).expect("control"),
                command,
                Cancellation::default(),
            )
            .await
            .expect("vertical slice");
        let digest = artifacts.stdout_blob().expect("large output is stored");
        let range = blobs.open_range(digest, 8, 0, 8).await.expect("blob read");
        assert_eq!(range.bytes(), b"artifact");
        let second_service = LocalExecutionService::new(
            LocalExecutor::new(1).expect("executor"),
            worktrees.clone(),
            blobs.clone(),
            3,
            16,
            fixture.0.join("scratch"),
        )
        .expect("second service");
        let (first, second) = tokio::join!(
            service.store_if_large(b"first output"),
            second_service.store_if_large(b"second output"),
        );
        assert!(first.is_ok() && second.is_ok());

        let failing_service = LocalExecutionService::new(
            LocalExecutor::new(1).expect("executor"),
            worktrees.clone(),
            blobs.clone(),
            3,
            4,
            fixture.0.join("scratch"),
        )
        .expect("failing service");
        let error = failing_service
            .store_if_large(b"output exceeds blob limit")
            .await
            .expect_err("blob limit must be enforced");
        assert!(std::error::Error::source(&error).is_some());

        let mut scratch = tokio::fs::read_dir(fixture.0.join("scratch"))
            .await
            .expect("scratch listing");
        assert!(scratch.next_entry().await.expect("entry").is_none());
        worktrees
            .remove(
                &repository,
                artifacts.worktree(),
                OperationControl::new(Duration::from_secs(2)).expect("control"),
            )
            .await
            .expect("clean worktree removed");
    }

    fn injected_command_error(kind: ErrorKind) -> Error {
        match kind {
            ErrorKind::InvalidConfiguration => {
                exec_local_err!(InvalidConfiguration, "injected command failure")
            }
            ErrorKind::ResourceLimit => exec_local_err!(ResourceLimit, "injected command failure"),
            ErrorKind::Spawn => exec_local_err!(Spawn, "injected command failure"),
            ErrorKind::Io => exec_local_err!(Io, "injected command failure"),
            ErrorKind::Cleanup => exec_local_err!(Cleanup, "injected command failure"),
            ErrorKind::Worktree => exec_local_err!(Worktree, "injected command failure"),
            ErrorKind::Blob => exec_local_err!(Blob, "injected command failure"),
            ErrorKind::Internal => exec_local_err!(Internal, "injected command failure"),
        }
    }

    #[test]
    fn translates_command_error_categories_without_collapsing_them() {
        let kinds = [
            ErrorKind::InvalidConfiguration,
            ErrorKind::ResourceLimit,
            ErrorKind::Spawn,
            ErrorKind::Io,
            ErrorKind::Cleanup,
            ErrorKind::Worktree,
            ErrorKind::Blob,
            ErrorKind::Internal,
        ];
        for kind in kinds {
            let expected = kind.clone();
            let translated = translate_command_error(injected_command_error(kind));
            assert_eq!(translated.kind(), expected);
            assert_eq!(translated.to_string(), "command execution failed");
            assert_eq!(
                std::error::Error::source(&translated)
                    .expect("translated command source")
                    .to_string(),
                "injected command failure"
            );
        }
    }

    #[derive(Clone, Copy)]
    struct PublicationFailureBlobStore;

    #[derive(Debug)]
    struct PublicationFailure;

    impl std::fmt::Display for PublicationFailure {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("injected publication failure")
        }
    }

    impl std::error::Error for PublicationFailure {}

    fn publication_failure() -> PublicationFailure {
        PublicationFailure
    }

    impl BlobStore for PublicationFailureBlobStore {
        type Error = PublicationFailure;

        fn put_file<'a>(
            &'a self,
            source: PathBuf,
            _expect: PutExpect,
        ) -> base::BoxFuture<'a, Result<blobs::BlobInfo, Self::Error>> {
            Box::pin(async move {
                let _remove_result = tokio::fs::remove_file(&source).await;
                let _create_result = tokio::fs::create_dir(&source).await;
                Err(publication_failure())
            })
        }

        fn open_range<'a>(
            &'a self,
            _digest: BlobDigest,
            _size: u64,
            _offset: u64,
            _len: usize,
        ) -> base::BoxFuture<'a, Result<blobs::BlobRange, Self::Error>> {
            Box::pin(async { Err(publication_failure()) })
        }

        fn exists<'a>(
            &'a self,
            _digest: BlobDigest,
        ) -> base::BoxFuture<'a, Result<bool, Self::Error>> {
            Box::pin(async { Err(publication_failure()) })
        }

        fn list<'a>(&'a self) -> base::BoxFuture<'a, Result<Vec<blobs::BlobEntry>, Self::Error>> {
            Box::pin(async { Err(publication_failure()) })
        }

        fn delete<'a>(
            &'a self,
            _digest: BlobDigest,
        ) -> base::BoxFuture<'a, Result<bool, Self::Error>> {
            Box::pin(async { Err(publication_failure()) })
        }

        fn collect_garbage<'a>(
            &'a self,
            _request: blobs::GcRequest,
        ) -> base::BoxFuture<'a, Result<blobs::GcReport, Self::Error>> {
            Box::pin(async { Err(publication_failure()) })
        }
    }

    #[tokio::test]
    async fn preserves_publication_source_when_staged_output_cleanup_fails() {
        let fixture = Fixture::new();
        let scratch = fixture.0.join("scratch");
        tokio::fs::create_dir_all(&scratch)
            .await
            .expect("scratch directory");
        let service = LocalExecutionService::new(
            LocalExecutor::new(1).expect("executor"),
            GitWorktreeManager::default(),
            PublicationFailureBlobStore,
            1,
            16,
            &scratch,
        )
        .expect("service");

        let error = service
            .store_if_large(b"oversized output")
            .await
            .expect_err("publication and cleanup failures");
        assert_eq!(error.kind(), ErrorKind::Blob);
        assert!(error.to_string().contains("failed to remove staged output"));
        let publication = std::error::Error::source(&error).expect("publication source");
        assert_eq!(publication.to_string(), "failed to store command output");
        assert_eq!(
            std::error::Error::source(publication)
                .expect("blob publication source")
                .to_string(),
            "injected publication failure"
        );
        let mut entries = tokio::fs::read_dir(&scratch)
            .await
            .expect("scratch listing");
        let staged = entries
            .next_entry()
            .await
            .expect("staged entry result")
            .expect("staged entry");
        assert!(staged.file_type().await.expect("staged type").is_dir());
        assert!(
            entries
                .next_entry()
                .await
                .expect("second entry result")
                .is_none()
        );
    }
}

fn now() -> Result<Timestamp, Error> {
    Timestamp::now()
        .map_err(|error| exec_local_err!(Internal, "system clock is unavailable", error,))
}
