//! Starting and ending the helper process.
use crate::prelude::*;

use std::{
    convert::Infallible,
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    sync::{Mutex, PoisonError},
    time::Duration,
};

use process_tree_base::TreeWatch;
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{ChildStderr, ChildStdin, ChildStdout, Command},
    time::{Instant, timeout_at},
};

/// How long a finished helper may take to exit by itself.
const EXIT_GRACE: Duration = Duration::from_secs(2);
/// How long a killed helper may take to be reaped before the reaper takes over.
const KILL_WAIT: Duration = Duration::from_secs(5);
const MAX_STDERR_TAIL: usize = 2048;
/// The exit code of the helper's allocator at its hard limit.
const EXIT_MEMORY: i32 = 65;
/// The exit code of a helper whose script thread panicked.
const EXIT_PANIC: i32 = 101;

/// The pipes of a started helper.
pub(crate) struct Pipes {
    pub(crate) stdin: ChildStdin,
    pub(crate) stdout: ChildStdout,
    pub(crate) stderr: ChildStderr,
}

/// Starts `helper` in `directory` with no inherited environment.
pub(crate) async fn launch(
    watch: &mut TreeWatch,
    helper: &Path,
    directory: &Path,
) -> Result<Pipes, Error> {
    private_directory(directory).await?;
    let mut command = Command::new(helper);
    command
        .env_clear()
        .current_dir(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Windows cannot load system libraries without it.
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", root);
    }
    let tree = watch
        .spawn(&mut command)
        .map_err(|error| script_err!(Launch, "cannot start the script helper", error))?;
    match (tree.take_stdin(), tree.take_stdout(), tree.take_stderr()) {
        (Some(stdin), Some(stdout), Some(stderr)) => Ok(Pipes {
            stdin,
            stdout,
            stderr,
        }),
        _ => Err(script_err!(Launch, "the script helper has no pipes")),
    }
}

/// Creates the helper's empty working directory for this user only.
async fn private_directory(directory: &Path) -> Result<(), Error> {
    let mut builder = tokio::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder
        .create(directory)
        .await
        .map_err(|error| script_err!(Launch, "cannot create the helper directory", error))
}

/// Finds the helper next to the running executable.
///
/// # Errors
/// [`ErrorKind::Launch`] when the path of the running executable is unknown.
/// The helper itself is not checked: a missing one fails the script run.
pub fn sibling_helper() -> Result<PathBuf, Error> {
    let executable = std::env::current_exe()
        .map_err(|error| script_err!(Launch, "cannot locate the running executable", error))?;
    Ok(executable.with_file_name(format!(
        "hn-code-script-host{}",
        std::env::consts::EXE_SUFFIX
    )))
}

/// Ends the helper. Returns whether its whole tree is gone, and its exit status if seen in time.
///
/// A helper that said it is `done` may exit by itself first. Whatever is left
/// afterwards goes to the reaper with everything the watch holds.
pub(crate) async fn end(mut watch: TreeWatch, done: bool) -> (bool, Option<ExitStatus>) {
    let Some(tree) = watch.tree() else {
        return (watch.finish(), None);
    };
    let mut exit = tree.exit();
    let patience = Instant::now() + if done { EXIT_GRACE } else { Duration::ZERO };
    if exit.is_none()
        && let Ok(Ok(status)) = timeout_at(patience, tree.wait()).await
    {
        exit = Some(status);
    }
    if !tree.disarm_if_empty() {
        let now = Instant::now();
        // On failure `finish` leaves the tree to the reaper.
        if tree.stop(now, now + KILL_WAIT).await.is_ok() {
            exit = exit.or(tree.exit());
        }
    }
    (watch.finish(), exit)
}

/// Explains a helper that ended without saying why.
pub(crate) fn explain(exit: Option<ExitStatus>) -> &'static str {
    match exit.and_then(|exit| exit.code()) {
        Some(EXIT_MEMORY) => {
            "the script used too much memory; keep less data at once and print or store summaries"
        }
        Some(EXIT_PANIC) => "the script engine crashed; simplify the script and run it again",
        _ => "the script engine stopped unexpectedly; simplify the script and run it again",
    }
}

/// The last bytes the helper wrote to its standard error, for the log.
#[derive(Debug, Default)]
pub(crate) struct StderrTail(Mutex<Vec<u8>>);

impl StderrTail {
    /// Reads `stderr` to its end, keeping only the tail. Then never resolves.
    pub(crate) async fn drain(&self, mut stderr: impl AsyncRead + Unpin) -> Infallible {
        let mut chunk = [0; 1024];
        while let Ok(count @ 1..) = stderr.read(&mut chunk).await {
            let mut tail = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            tail.extend_from_slice(chunk.get(..count).unwrap_or_default());
            let excess = tail.len().saturating_sub(MAX_STDERR_TAIL);
            tail.drain(..excess);
        }
        std::future::pending().await
    }

    pub(crate) fn text(&self) -> String {
        let tail = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(&tail).trim().to_owned()
    }
}
