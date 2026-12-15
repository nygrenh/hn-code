//! Bounded, cancellable, non-interactive git child processes.
use crate::prelude::*;

use folder::OperationControl;
use std::{
    ffi::{OsStr, OsString},
    path::Path,
    process::{ExitStatus, Stdio},
};
use tokio::{io::AsyncReadExt, process::Command};

mod kill;

/// Captured stdout bound for plain queries.
pub(crate) const QUERY_OUTPUT_BYTES: usize = 64 * 1024;
const READ_CHUNK_BYTES: usize = 8 * 1024;
/// Inherited variables that would redirect git to another repository or index.
const SCRUBBED_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_QUARANTINE_PATH",
    "GIT_REPLACE_REF_BASE",
];

/// What happens to stdout.
pub(crate) enum Stdout {
    Discard,
    /// Keep at most `limit` bytes; more is [`ErrorKind::OutputTooLarge`].
    Capture(usize),
    /// Keep at most `limit` bytes and drop the rest.
    Truncate(usize),
}

pub(crate) struct Output {
    pub(crate) status: ExitStatus,
    pub(crate) stdout: Vec<u8>,
}

impl Output {
    /// Returns stdout as trimmed UTF-8.
    pub(crate) fn text(&self) -> Result<&str, Error> {
        std::str::from_utf8(&self.stdout)
            .map(str::trim)
            .map_err(|error| folder_git_err!(Git, "git output is not utf-8", error))
    }
}

/// The git executable and the variables set for its children.
#[derive(Clone, Debug)]
pub(crate) struct Git {
    program: OsString,
    env: Vec<(&'static str, OsString)>,
}

impl Git {
    pub(crate) const fn new(program: OsString) -> Self {
        Self {
            program,
            env: Vec::new(),
        }
    }

    /// Returns this git with `env` set on every child.
    pub(crate) fn with_env(&self, env: Vec<(&'static str, OsString)>) -> Self {
        Self {
            program: self.program.clone(),
            env,
        }
    }

    /// Runs git and returns its status and stdout, whatever the exit code.
    pub(crate) async fn run(
        &self,
        directory: &Path,
        arguments: &[&OsStr],
        control: &OperationControl,
        stdout: Stdout,
    ) -> Result<Output, Error> {
        check(control)?;
        let mut command = Command::new(&self.program);
        command
            .current_dir(directory)
            .args(arguments)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_PAGER", "cat")
            .env("GIT_EDITOR", "true")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(match stdout {
                Stdout::Discard => Stdio::null(),
                _ => Stdio::piped(),
            })
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for name in SCRUBBED_ENV {
            command.env_remove(name);
        }
        for (name, value) in &self.env {
            command.env(name, value);
        }
        let (mut child, tree) = kill::spawn(&mut command)?;
        let pipe = child.stdout.take();
        let read = read_stdout(pipe, stdout);
        tokio::pin!(read);
        let deadline = tokio::time::Instant::from_std(control.deadline());
        let mut status = None;
        let mut captured = None;
        loop {
            if let (Some(status), Some(_)) = (status, &captured)
                && let Some(stdout) = captured.take()
            {
                kill::reap_tree(&tree)?;
                return Ok(Output { status, stdout });
            }
            tokio::select! {
                result = child.wait(), if status.is_none() => {
                    status = Some(result.map_err(|error| folder_git_err!(Io, "failed to wait for git", error))?);
                }
                result = &mut read, if captured.is_none() => match result {
                    Ok(output) => captured = Some(output),
                    Err(error) => {
                        kill::terminate(&mut child, &tree, status.is_some()).await?;
                        return Err(error);
                    }
                },
                () = tokio::time::sleep_until(deadline) => {
                    kill::terminate(&mut child, &tree, status.is_some()).await?;
                    return Err(folder_git_err!(Timeout, "git operation timed out"));
                }
                () = control.cancellation().cancelled() => {
                    kill::terminate(&mut child, &tree, status.is_some()).await?;
                    return Err(folder_git_err!(Cancelled, "git operation was cancelled"));
                }
            }
        }
    }

    /// Runs a command that must succeed, discarding its output.
    pub(crate) async fn ok(
        &self,
        directory: &Path,
        arguments: &[&OsStr],
        control: &OperationControl,
    ) -> Result<(), Error> {
        let output = self
            .run(directory, arguments, control, Stdout::Discard)
            .await?;
        if output.status.success() {
            Ok(())
        } else {
            Err(folder_git_err!(Git, "git command failed"))
        }
    }
}

/// Maps a cancelled or expired control to the adapter error.
pub(crate) fn check(control: &OperationControl) -> Result<(), Error> {
    if control.is_cancelled() {
        return Err(folder_git_err!(Cancelled, "git operation was cancelled"));
    }
    if control.remaining().is_none() {
        return Err(folder_git_err!(Timeout, "git operation timed out"));
    }
    Ok(())
}

async fn read_stdout(
    pipe: Option<tokio::process::ChildStdout>,
    mode: Stdout,
) -> Result<Vec<u8>, Error> {
    let Some(mut pipe) = pipe else {
        return Ok(Vec::new());
    };
    let mut bytes = Vec::new();
    let mut chunk = vec![0_u8; READ_CHUNK_BYTES];
    loop {
        let length = pipe
            .read(&mut chunk)
            .await
            .map_err(|error| folder_git_err!(Io, "failed to read git output", error))?;
        let Some(data) = chunk.get(..length).filter(|data| !data.is_empty()) else {
            return Ok(bytes);
        };
        match &mode {
            Stdout::Discard => {}
            Stdout::Capture(limit) | Stdout::Truncate(limit) => {
                let room = limit.saturating_sub(bytes.len());
                if data.len() > room && matches!(mode, Stdout::Capture(_)) {
                    return Err(folder_git_err!(
                        OutputTooLarge,
                        "git output exceeded its limit"
                    ));
                }
                bytes.extend_from_slice(data.get(..data.len().min(room)).unwrap_or_default());
            }
        }
    }
}

/// Borrows a string as one argv item.
pub(crate) fn os(value: &str) -> &OsStr {
    OsStr::new(value)
}
