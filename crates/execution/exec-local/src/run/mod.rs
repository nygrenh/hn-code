//! One supervised execution.
use crate::prelude::*;

#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::{
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
};

use exec::{CommandOutput, CommandRequest, CommandResult, CommandStatus, ExecutionIo, Termination};
use tokio::{
    process::Command,
    time::{Instant, sleep_until},
};

use process_tree_base::{StopKind, TreeWatch};

use crate::{executor::into_port, pump::pump};

/// Why the run loop stopped the group itself.
#[derive(Clone, Copy)]
enum Stop {
    TimedOut,
    Cancelled,
    OutputFailed,
}

/// Runs `request` under `executor`'s limits; see [`exec::CommandExecutor::execute`].
pub(crate) async fn run(
    executor: &LocalExecutor,
    root: &Path,
    request: CommandRequest,
    io: ExecutionIo<'_>,
) -> Result<CommandResult, exec::Error> {
    let mut watch = TreeWatch::new(executor.reaper(), io.closed_notice().cloned());
    let result = supervise(&mut watch, executor, root, request, io).await;
    if result.is_ok() {
        watch.finish();
    }
    // A failure may leave processes, so the reaper confirms the end instead.
    result
}

async fn supervise(
    watch: &mut TreeWatch,
    executor: &LocalExecutor,
    root: &Path,
    request: CommandRequest,
    io: ExecutionIo<'_>,
) -> Result<CommandResult, exec::Error> {
    let started = Instant::now();
    let config = executor.config();
    let deadline = started + request.timeout().min(config.max_timeout());
    let cancellation = io.cancellation().clone();

    let permit = tokio::select! {
        biased;
        () = cancellation.cancelled() => {
            return not_started(CommandStatus::Cancelled { termination: Termination::NotStarted }, started);
        }
        () = sleep_until(deadline) => {
            return not_started(CommandStatus::TimedOut { termination: Termination::NotStarted }, started);
        }
        permit = executor.process_slots().acquire() => permit.map_err(into_port)?,
    };

    // Resolved after the wait for a slot, as the folder may change meanwhile.
    let directory = resolve_directory(root, &request).await.map_err(into_port)?;
    // Every wait is over, so nothing can change between this answer and the start.
    if !io.may_launch() {
        return Err(into_port(exec_local_err!(
            EnvironmentChanged,
            "the project's environment changed before the command started"
        )));
    }
    watch.hold(permit);
    let tree = watch
        .spawn(&mut command(executor, &request, &directory))
        .map_err(|error| {
            into_port(exec_local_err!(
                Spawn,
                "failed to start contained command",
                error
            ))
        })?;
    let stdout = tree.take_stdout();
    let stderr = tree.take_stderr();
    let (Some(stdout), Some(stderr)) = (stdout, stderr) else {
        return Err(into_port(exec_local_err!(
            Internal,
            "command pipes are unavailable"
        )));
    };
    let output = pump(
        stdout,
        stderr,
        io.spool(),
        io.progress(),
        request.preview_limit(),
    );
    tokio::pin!(output);

    let mut pumped = None;
    let stop = loop {
        tokio::select! {
            status = tree.wait() => {
                status.map_err(|error| into_port(exec_local_err!(Io, "failed to wait for command", error)))?;
                break None;
            }
            result = &mut output, if pumped.is_none() => {
                let failed = result.is_err();
                pumped = Some(result);
                if failed {
                    break Some(Stop::OutputFailed);
                }
            }
            () = sleep_until(deadline) => break Some(Stop::TimedOut),
            () = cancellation.cancelled() => break Some(Stop::Cancelled),
        }
    };

    // The leader is done or must stop; descendants never outlive the call.
    let grace_end = Instant::now() + config.kill_grace();
    let cleanup_end = grace_end + config.drain_deadline();
    let termination = if stop.is_some() || !tree.disarm_if_empty() {
        let kind = tree.stop(grace_end, cleanup_end).await.map_err(|error| {
            into_port(exec_local_err!(
                Cleanup,
                "failed to stop command tree",
                error
            ))
        })?;
        Some(match kind {
            StopKind::Terminated => Termination::Terminated,
            StopKind::Killed => Termination::Killed,
        })
    } else {
        None
    };
    let tail = match pumped {
        Some(result) => result?,
        None => tokio::time::timeout_at(cleanup_end, &mut output)
            .await
            .map_err(|error| {
                into_port(exec_local_err!(
                    Cleanup,
                    "command output pipes stayed open",
                    error
                ))
            })??,
    };

    let status = match (stop, termination) {
        (Some(Stop::TimedOut), Some(termination)) => CommandStatus::TimedOut { termination },
        (Some(Stop::Cancelled), Some(termination)) => CommandStatus::Cancelled { termination },
        (None, _) => exit_status(tree.exit()).map_err(into_port)?,
        (Some(Stop::OutputFailed), _) | (Some(_), None) => {
            return Err(into_port(exec_local_err!(
                Internal,
                "command stop was not recorded"
            )));
        }
    };

    let blob = if tail.truncated() {
        let published = tokio::time::timeout(config.spool_deadline(), io.spool().publish())
            .await
            .map_err(|error| {
                error_base::translate(
                    exec_local_err!(Io, "publishing command output timed out", error),
                    exec::ErrorKind::Spool,
                    "publishing command output timed out",
                )
            })?
            .map_err(|error| {
                error_base::translate(
                    error,
                    exec::ErrorKind::Spool,
                    "failed to publish command output",
                )
            })?;
        Some(published)
    } else {
        None
    };
    let (preview, total) = tail.into_parts();
    let output = CommandOutput::new(preview, total, blob)?;
    Ok(CommandResult::new(status, output, started.elapsed()))
}

fn command(executor: &LocalExecutor, request: &CommandRequest, directory: &Path) -> Command {
    let line = request.command();
    let mut command = match (line.as_argv(), line.as_shell()) {
        (Some((program, arguments)), _) => {
            let mut command = Command::new(program);
            command.args(arguments);
            command
        }
        (None, script) => shell(script.unwrap_or_default()),
    };
    command.env_clear();
    for key in request.environment().inherited() {
        if let Some(value) = executor.parent_variable(key) {
            command.env(key, value);
        }
    }
    command.envs(request.environment().explicit());
    command
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

#[cfg(unix)]
fn shell(script: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command.arg("-c").arg(script);
    command
}

/// `cmd.exe` runs the script verbatim: `/S` strips only the outer quotes.
#[cfg(windows)]
fn shell(script: &str) -> Command {
    let mut command = Command::new("cmd.exe");
    command.raw_arg(format!("/D /S /C \"{script}\""));
    command
}

/// Resolves the working directory and confines it to the canonical root.
async fn resolve_directory(root: &Path, request: &CommandRequest) -> Result<PathBuf, Error> {
    if !root.is_absolute() {
        return Err(exec_local_err!(
            InvalidDirectory,
            "execution root must be absolute"
        ));
    }
    let root = tokio::fs::canonicalize(root).await.map_err(|error| {
        exec_local_err!(InvalidDirectory, "execution root is unavailable", error)
    })?;
    let target = request
        .directory()
        .map_or_else(|| root.clone(), |relative| root.join(relative));
    let target = tokio::fs::canonicalize(&target).await.map_err(|error| {
        exec_local_err!(InvalidDirectory, "working directory is unavailable", error)
    })?;
    if !target.starts_with(&root) {
        return Err(exec_local_err!(
            InvalidDirectory,
            "working directory escapes the execution root"
        ));
    }
    let metadata = tokio::fs::metadata(&target).await.map_err(|error| {
        exec_local_err!(InvalidDirectory, "working directory is unavailable", error)
    })?;
    if !metadata.is_dir() {
        return Err(exec_local_err!(
            InvalidDirectory,
            "working directory is not a directory"
        ));
    }
    Ok(target)
}

fn exit_status(exit: Option<ExitStatus>) -> Result<CommandStatus, Error> {
    let status = exit.ok_or_else(|| exec_local_err!(Internal, "command exit was not observed"))?;
    if let Some(code) = status.code() {
        return Ok(CommandStatus::Exited { code });
    }
    #[cfg(unix)]
    if let Some(signal) = status.signal() {
        return Ok(CommandStatus::Signaled { signal });
    }
    Err(exec_local_err!(Internal, "command exit status is unknown"))
}

fn not_started(status: CommandStatus, started: Instant) -> Result<CommandResult, exec::Error> {
    let output = CommandOutput::new(Vec::new(), 0, None)?;
    Ok(CommandResult::new(status, output, started.elapsed()))
}
