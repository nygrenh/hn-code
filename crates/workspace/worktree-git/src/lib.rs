//! Non-interactive Git worktree adapter.
#![forbid(unsafe_code)]

use base::BoxFuture;
use std::{ffi::OsString, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::AsyncReadExt,
    process::{Child, Command},
    time::Instant,
};
use worktree::{OperationControl, Worktree, WorktreeManager, WorktreeRequest};

pub use workspace::WorkspaceInspection;

error_base::define_error!(
    Error,
    ErrorKind,
    worktree_git_err {
        Collision,
        Dirty,
        NotFound,
        Spawn,
        InvalidConfiguration,
        Git,
        Io,
        Timeout,
        Cancelled,
        Cleanup,
        Internal
    }
);

const MAX_GIT_OUTPUT: usize = 64 * 1024;

mod workspace;

#[cfg(all(test, target_os = "linux"))]
mod tests;

#[derive(Clone, Debug)]
/// Git-backed worktree manager using non-interactive argv invocations.
pub struct GitWorktreeManager {
    git: OsString,
    max_timeout: Duration,
}
impl Default for GitWorktreeManager {
    fn default() -> Self {
        Self {
            git: OsString::from("git"),
            max_timeout: Duration::from_secs(30),
        }
    }
}
impl GitWorktreeManager {
    fn fresh_deadline(&self, control: &OperationControl) -> Instant {
        Instant::now() + control.timeout().min(self.max_timeout)
    }

    /// Selects the Git executable and adapter deadline cap.
    ///
    /// # Errors
    /// Returns [`ErrorKind::InvalidConfiguration`] for an empty executable or zero timeout. No process starts.
    ///
    /// # Panics
    /// This operation does not panic for executable or duration input.
    pub fn new(git: impl Into<OsString>, max_timeout: Duration) -> Result<Self, Error> {
        let git = git.into();
        if git.is_empty() || max_timeout.is_zero() {
            return Err(worktree_git_err!(
                InvalidConfiguration,
                "Git adapter configuration is invalid"
            ));
        }
        Ok(Self { git, max_timeout })
    }

    /// Force-removes an execution-owned worktree and its generated branch.
    ///
    /// # Errors
    /// Returns bounded Git, timeout, cancellation, or cleanup errors. The
    /// worktree may already be removed if branch deletion fails; callers must
    /// treat that state as explicit partial cleanup.
    ///
    /// # Cancellation
    /// Each Git child is terminated and drained before return. Cancellation
    /// between removal and branch deletion leaves only the generated branch.
    /// No task is detached.
    ///
    /// # Panics
    /// This method does not panic for missing or dirty execution worktrees.
    pub async fn force_remove_execution(
        &self,
        repository: &Path,
        worktree: &Worktree,
        control: OperationControl,
    ) -> Result<(), Error> {
        let deadline = self.fresh_deadline(&control);
        run_git(
            &self.git,
            repository,
            &[
                OsString::from("worktree"),
                OsString::from("remove"),
                OsString::from("--force"),
                worktree.path().as_os_str().to_owned(),
            ],
            deadline,
            &control,
        )
        .await?;
        let deadline = self.fresh_deadline(&control);
        run_git(
            &self.git,
            repository,
            &[
                OsString::from("branch"),
                OsString::from("-D"),
                OsString::from(worktree.branch().as_str()),
            ],
            deadline,
            &control,
        )
        .await
    }
}

impl WorktreeManager for GitWorktreeManager {
    type Error = Error;
    fn create<'a>(
        &'a self,
        request: WorktreeRequest,
        control: OperationControl,
    ) -> BoxFuture<'a, Result<Worktree, Error>> {
        Box::pin(async move {
            let deadline = self.fresh_deadline(&control);
            if control.is_cancelled() {
                return Err(worktree_git_err!(
                    Cancelled,
                    "Git worktree creation was cancelled"
                ));
            }
            if tokio::fs::try_exists(request.destination())
                .await
                .map_err(io_error)?
            {
                return Err(worktree_git_err!(
                    Collision,
                    "worktree destination already exists"
                ));
            }
            let arguments = vec![
                OsString::from("worktree"),
                OsString::from("add"),
                OsString::from("-b"),
                OsString::from(request.branch().as_str()),
                request.destination().as_os_str().to_owned(),
                OsString::from(request.start_point()),
            ];
            run_git(
                &self.git,
                request.repository(),
                &arguments,
                deadline,
                &control,
            )
            .await?;
            Worktree::new(
                request.destination().to_path_buf(),
                request.branch().clone(),
            )
            .map_err(|error| {
                worktree_git_err!(Internal, "Git returned an invalid worktree", error,)
            })
        })
    }
    fn remove<'a>(
        &'a self,
        repository: &'a Path,
        worktree: &'a Worktree,
        control: OperationControl,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            let deadline = self.fresh_deadline(&control);
            if control.is_cancelled() {
                return Err(worktree_git_err!(
                    Cancelled,
                    "Git worktree removal was cancelled"
                ));
            }
            if !tokio::fs::try_exists(worktree.path())
                .await
                .map_err(io_error)?
            {
                return Err(worktree_git_err!(NotFound, "worktree does not exist"));
            }
            let status = run_git_output(
                &self.git,
                worktree.path(),
                &[
                    OsString::from("status"),
                    OsString::from("--porcelain=v1"),
                    OsString::from("--ignored"),
                ],
                deadline,
                &control,
                true,
            )
            .await?;
            if !status.stdout.is_empty() {
                return Err(worktree_git_err!(
                    Dirty,
                    "worktree contains uncommitted changes"
                ));
            }
            run_git(
                &self.git,
                repository,
                &[
                    OsString::from("worktree"),
                    OsString::from("remove"),
                    worktree.path().as_os_str().to_owned(),
                ],
                deadline,
                &control,
            )
            .await
        })
    }
}

async fn run_git(
    git: &std::ffi::OsStr,
    directory: &Path,
    arguments: &[OsString],
    deadline: Instant,
    control: &OperationControl,
) -> Result<(), Error> {
    let output = run_git_output(git, directory, arguments, deadline, control, false).await?;
    if output.status.success() {
        Ok(())
    } else {
        Err(worktree_git_err!(Git, "git worktree operation failed"))
    }
}

async fn run_git_output(
    git: &std::ffi::OsStr,
    directory: &Path,
    arguments: &[OsString],
    deadline: Instant,
    control: &OperationControl,
    capture_stdout: bool,
) -> Result<GitOutput, Error> {
    run_git_output_policy(
        git,
        directory,
        arguments,
        deadline,
        control,
        capture_stdout,
        OutputPolicy::Reject,
    )
    .await
}

#[derive(Clone, Copy)]
enum OutputPolicy {
    Reject,
    Truncate,
}

async fn run_git_output_policy(
    git: &std::ffi::OsStr,
    directory: &Path,
    arguments: &[OsString],
    deadline: Instant,
    control: &OperationControl,
    capture_stdout: bool,
    policy: OutputPolicy,
) -> Result<GitOutput, Error> {
    let mut command = Command::new(git);
    command
        .current_dir(directory)
        .args(arguments)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(if capture_stdout {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.as_std_mut().process_group(0);
    }
    let mut child = command
        .spawn()
        .map_err(|error| worktree_git_err!(Spawn, "failed to run git", error,))?;
    let process_group = child.id();
    let mut direct_status: Option<std::process::ExitStatus> = None;
    let mut stdout = if capture_stdout {
        None
    } else {
        Some((Vec::new(), false))
    };
    let stdout_pipe = if capture_stdout {
        Some(
            child
                .stdout
                .take()
                .ok_or_else(|| worktree_git_err!(Internal, "Git stdout pipe is unavailable"))?,
        )
    } else {
        None
    };
    let read_stdout = Box::pin(async move {
        let mut bytes = Vec::with_capacity(4096);
        let mut pipe = stdout_pipe
            .ok_or_else(|| worktree_git_err!(Internal, "Git stdout pipe is unavailable"))?;
        let mut truncated = false;
        let mut chunk = [0_u8; 4096];
        loop {
            let length = pipe.read(&mut chunk).await.map_err(io_error)?;
            if length == 0 {
                break;
            }
            let available = MAX_GIT_OUTPUT.saturating_sub(bytes.len());
            bytes.extend_from_slice(
                chunk
                    .get(..length.min(available))
                    .ok_or_else(|| worktree_git_err!(Internal, "git capture length is invalid"))?,
            );
            if length > available {
                match policy {
                    OutputPolicy::Reject => {
                        return Err(worktree_git_err!(Git, "git output exceeded its limit"));
                    }
                    OutputPolicy::Truncate => truncated = true,
                }
            }
        }
        Ok((bytes, truncated))
    });
    tokio::pin!(read_stdout);
    loop {
        if let (Some(status), true) = (direct_status, stdout.is_some()) {
            #[cfg(unix)]
            terminate_remaining_group(process_group).await?;
            let (stdout, truncated) = stdout
                .take()
                .ok_or_else(|| worktree_git_err!(Internal, "git output was not drained"))?;
            return Ok(GitOutput {
                status,
                stdout,
                truncated,
            });
        }
        tokio::select! {
            result = child.wait(), if direct_status.is_none() => direct_status = Some(result.map_err(io_error)?),
            result = &mut read_stdout, if stdout.is_none() => stdout = Some(match result {
                Ok(bytes) => bytes,
                Err(error) => {
                    terminate_git(&mut child, process_group, direct_status.is_some()).await?;
                    return Err(error);
                }
            }),
            () = tokio::time::sleep_until(deadline) => {
                terminate_git(&mut child, process_group, direct_status.is_some()).await?;
                return Err(worktree_git_err!(Timeout, "Git operation timed out"));
            },
            () = tokio::time::sleep(Duration::from_millis(10)) => {
                if control.is_cancelled() {
                    terminate_git(&mut child, process_group, direct_status.is_some()).await?;
                    return Err(worktree_git_err!(Cancelled, "Git operation was cancelled"));
                }
            }
        }
    }
}

struct GitOutput {
    status: std::process::ExitStatus,
    stdout: Vec<u8>,
    truncated: bool,
}

async fn terminate_git(
    child: &mut Child,
    process_group: Option<u32>,
    direct_exited: bool,
) -> Result<(), Error> {
    #[cfg(unix)]
    if let Some(id) = process_group {
        signal_group(id, "-KILL").await?;
    }
    if !direct_exited {
        child
            .start_kill()
            .map_err(|error| worktree_git_err!(Cleanup, "failed to terminate Git", error,))?;
        child
            .wait()
            .await
            .map_err(|error| worktree_git_err!(Cleanup, "failed to drain Git", error,))?;
    }
    Ok(())
}

#[cfg(unix)]
async fn terminate_remaining_group(process_group: Option<u32>) -> Result<(), Error> {
    if let Some(id) = process_group
        && group_exists(id).await?
    {
        signal_group(id, "-KILL").await?;
    }
    Ok(())
}

#[cfg(unix)]
async fn group_exists(id: u32) -> Result<bool, Error> {
    Ok(run_kill(id, "-0").await?.success())
}

#[cfg(unix)]
async fn signal_group(id: u32, signal: &str) -> Result<(), Error> {
    let status = run_kill(id, signal).await?;
    if !status.success() {
        let source = std::io::Error::other(format!("kill exited with {status}"));
        return Err(worktree_git_err!(
            Cleanup,
            "Git process-group signal failed",
            source,
        ));
    }
    tokio::time::sleep(Duration::from_millis(10)).await;
    Ok(())
}

#[cfg(unix)]
async fn run_kill(id: u32, signal: &str) -> Result<std::process::ExitStatus, Error> {
    let group = format!("-{id}");
    #[cfg(target_os = "linux")]
    let kill = "/bin/kill";
    #[cfg(not(target_os = "linux"))]
    let kill = "kill";
    Command::new(kill)
        .args([signal, "--", &group])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .status()
        .await
        .map_err(|error| worktree_git_err!(Cleanup, "failed to signal Git process group", error,))
}

fn io_error(error: std::io::Error) -> Error {
    worktree_git_err!(Io, "worktree filesystem operation failed", error,)
}

fn _assert_send_sync<T: Send + Sync>() {}
const _: fn() = _assert_send_sync::<GitWorktreeManager>;

pub mod prelude;

pub mod re_exports;
