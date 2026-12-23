//! Bounded, cancellable git and Nix child processes.
use crate::prelude::*;

use std::{fmt, process::ExitStatus, process::Stdio, time::Duration};

use process_tree_base::{ClosedNotice, ProcessTree, TreeReaper, TreeWatch};
use runtime_base::CancellationToken;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::{Instant, sleep_until},
};

/// How long a stopped process may take to end by itself.
const GRACE: Duration = Duration::from_secs(2);
/// How long a killed process may take to be reaped before the reaper takes over.
const KILL_WAIT: Duration = Duration::from_secs(5);
/// How much of the end of standard error is kept.
const STDERR_TAIL: usize = 16 * 1024;

/// How the caller bounds one operation.
#[derive(Clone)]
pub struct Control {
    cancellation: CancellationToken,
    deadline: Instant,
    closed: Option<ClosedNotice>,
}

impl Control {
    /// Ends the operation when `cancellation` fires or `deadline` passes.
    pub fn new(cancellation: CancellationToken, deadline: std::time::Instant) -> Self {
        Self {
            cancellation,
            deadline: Instant::from_std(deadline),
            closed: None,
        }
    }

    /// Calls `notice` once processes that outlived the operation are gone.
    ///
    /// That happens only after the operation was dropped or failed with
    /// [`ErrorKind::Cleanup`].
    #[must_use]
    pub fn with_closed_notice(mut self, notice: ClosedNotice) -> Self {
        self.closed = Some(notice);
        self
    }

    pub(crate) fn check(&self) -> Result<(), Error> {
        if self.cancellation.is_cancelled() {
            return Err(cancelled());
        }
        if Instant::now() >= self.deadline {
            return Err(timed_out());
        }
        Ok(())
    }

    /// Waits for `work` within the bounds of the operation.
    pub(crate) async fn bound<T>(&self, work: impl Future<Output = T>) -> Result<T, Error> {
        tokio::select! {
            biased;
            error = self.ended() => Err(error),
            done = work => Ok(done),
        }
    }

    /// Resolves with the reason the operation must end.
    async fn ended(&self) -> Error {
        tokio::select! {
            biased;
            () = self.cancellation.cancelled() => cancelled(),
            () = sleep_until(self.deadline) => timed_out(),
        }
    }
}

impl fmt::Debug for Control {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Control")
            .field("cancelled", &self.cancellation.is_cancelled())
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

/// What a finished process left.
pub(crate) struct Output {
    pub(crate) status: ExitStatus,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

/// Runs `command` with `input` and keeps at most `limit` bytes of its output.
///
/// More output, the deadline and a cancellation stop the whole process tree. A
/// program that does not exist is [`ErrorKind::Unavailable`].
pub(crate) async fn run(
    command: &mut Command,
    input: Vec<u8>,
    limit: usize,
    reaper: &TreeReaper,
    control: &Control,
) -> Result<Output, Error> {
    control.check()?;
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut watch = TreeWatch::new(Some(reaper.clone()), control.closed.clone());
    let tree = watch
        .spawn(command)
        .map_err(|error| env_nix_err!(Unavailable, "cannot start the program", error))?;
    let outcome = tokio::select! {
        biased;
        error = control.ended() => Err(error),
        done = exchange(tree, input, limit) => done,
    };
    if !tree.disarm_if_empty() {
        let now = Instant::now();
        let grace = if outcome.is_ok() {
            Duration::ZERO
        } else {
            GRACE
        };
        // On failure `finish` leaves the tree to the reaper.
        if let Err(error) = tree.stop(now + grace, now + grace + KILL_WAIT).await {
            tracing::warn!(%error, "a process did not stop in time");
        }
    }
    if watch.finish() {
        outcome
    } else {
        Err(env_nix_err!(
            Cleanup,
            "a process of the operation may still run"
        ))
    }
}

async fn exchange(tree: &mut ProcessTree, input: Vec<u8>, limit: usize) -> Result<Output, Error> {
    let (Some(mut stdin), Some(stdout), Some(stderr)) =
        (tree.take_stdin(), tree.take_stdout(), tree.take_stderr())
    else {
        return Err(env_nix_err!(Io, "the program has no pipes"));
    };
    let write = async move {
        // A program that ends early says why in its status.
        if let Err(error) = stdin.write_all(&input).await {
            tracing::debug!(%error, "the program did not read its input");
        }
    };
    let ((), stdout, stderr) = tokio::try_join!(
        async {
            write.await;
            Ok(())
        },
        read_all(stdout, limit),
        read_tail(stderr),
    )?;
    let status = tree
        .wait()
        .await
        .map_err(|error| env_nix_err!(Cleanup, "cannot wait for the program", error))?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

async fn read_all(pipe: impl AsyncRead + Unpin, limit: usize) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    pipe.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|error| env_nix_err!(Io, "cannot read the program's output", error))?;
    if bytes.len() > limit {
        return Err(env_nix_err!(
            TooLarge,
            format!("the program wrote more than {limit} bytes")
        ));
    }
    Ok(bytes)
}

async fn read_tail(mut pipe: impl AsyncRead + Unpin) -> Result<Vec<u8>, Error> {
    let mut tail = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        let count = pipe
            .read(&mut chunk)
            .await
            .map_err(|error| env_nix_err!(Io, "cannot read the program's messages", error))?;
        if count == 0 {
            return Ok(tail);
        }
        tail.extend_from_slice(chunk.get(..count).unwrap_or_default());
        let excess = tail.len().saturating_sub(STDERR_TAIL);
        tail.drain(..excess);
    }
}

fn cancelled() -> Error {
    env_nix_err!(Cancelled, "the operation was cancelled")
}

fn timed_out() -> Error {
    env_nix_err!(TimedOut, "the operation did not finish in time")
}
