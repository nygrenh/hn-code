//! Bounded execution of a short-lived `hn-code-master` controller command.
use crate::prelude::*;

use std::{
    io::Read,
    process::{Command, ExitStatus, Stdio},
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// Most output kept per stream; the rest is drained and dropped.
const MAX_OUTPUT: u64 = 16 * 1024;
/// Margin beyond the caller's timeout before the controller is killed.
const MARGIN: Duration = Duration::from_secs(10);

/// A finished controller run.
pub(crate) struct Finished {
    pub(crate) status: ExitStatus,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

impl Finished {
    /// The master's own last error line, without the program prefix and kind suffix.
    pub(crate) fn cause(&self) -> Option<String> {
        let line = self
            .stderr
            .lines()
            .rev()
            .find_map(|line| line.strip_prefix("hn-code-master: "))?;
        let message = match line.rsplit_once(" (") {
            Some((message, kind)) if kind.ends_with(')') => message,
            _ => line,
        };
        Some(message.to_owned())
    }
}

/// Runs `command` with piped output and waits at most `timeout` plus a margin.
///
/// # Errors
///
/// `InvalidTimeout` for a zero or unrepresentable bound, `Io` when it cannot start or be
/// inspected, `Timeout` when it does not finish (it is killed and reaped).
pub(crate) fn run(command: &mut Command, timeout: Duration) -> Result<Finished, Error> {
    let bound = timeout
        .checked_add(MARGIN)
        .and_then(|bound| Instant::now().checked_add(bound))
        .filter(|_| !timeout.is_zero())
        .ok_or_else(|| process_err!(InvalidTimeout, "startup timeout is invalid"))?;
    crate::platform::detach(command);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| process_err!(Io, "master executable could not start", error))?;
    let stdout = child.stdout.take().map(capture);
    let stderr = child.stderr.take().map(capture);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < bound => std::thread::sleep(Duration::from_millis(20)),
            result => {
                let failure = match result {
                    Err(error) => {
                        process_err!(Io, "master controller could not be inspected", error)
                    }
                    _ => process_err!(Timeout, "master controller did not finish in time"),
                };
                child.kill().map_err(|error| {
                    process_err!(Io, "master controller could not be stopped", error)
                })?;
                child.wait().map_err(|error| {
                    process_err!(Io, "master controller could not be reaped", error)
                })?;
                return Err(failure);
            }
        }
    };
    Ok(Finished {
        status,
        stdout: collect(stdout),
        stderr: collect(stderr),
    })
}

fn capture(mut stream: impl Read + Send + 'static) -> JoinHandle<String> {
    std::thread::spawn(move || {
        let mut text = String::new();
        // Lossy on purpose: the text only feeds messages and a link check.
        let mut bytes = Vec::new();
        if (&mut stream)
            .take(MAX_OUTPUT)
            .read_to_end(&mut bytes)
            .is_ok()
        {
            text = String::from_utf8_lossy(&bytes).into_owned();
        }
        // Keep draining so the writer never blocks on a full pipe.
        match std::io::copy(&mut stream, &mut std::io::sink()) {
            Ok(_) | Err(_) => {}
        }
        text
    })
}

fn collect(handle: Option<JoinHandle<String>>) -> String {
    handle
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default()
}
