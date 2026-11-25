//! Blocking bridge to the master executable's background controller.
use crate::prelude::*;

use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
mod platform;

/// Starts or reuses a persistent local master and returns a single-use pairing URI.
///
/// Blocks until readiness for `timeout`, plus a cleanup margin. Async callers must
/// run this in a blocking pool and await its completion: it has no cancellation
/// point. A successful master intentionally survives the caller. A failed startup
/// kills and reaps the newly started master; an existing master is left running.
/// The executable is resolved beside the caller, then on PATH. Logs are appended
/// under the data directory by the master.
///
/// # Errors
///
/// `InvalidTimeout` for a zero or unrepresentable bound, `Io` for process or output
/// failures, `Startup` when the controller rejects startup, `Timeout` if it stalls.
/// Data directory initialization and an expiring unused invite can remain on error.
///
/// # Panics
///
/// Does not intentionally panic.
pub fn start_background_master(data_dir: &Path, timeout: Duration) -> Result<String, Error> {
    let executable = std::env::current_exe()
        .ok()
        .map(|path| path.with_file_name(format!("tau-master{}", std::env::consts::EXE_SUFFIX)))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| format!("tau-master{}", std::env::consts::EXE_SUFFIX).into());
    let mut command = Command::new(executable);
    command
        .arg("--data-dir")
        .arg(data_dir)
        .arg("background")
        .arg("--timeout-ms")
        .arg(timeout.as_millis().to_string());
    run(&mut command, timeout)
}

fn run(command: &mut Command, timeout: Duration) -> Result<String, Error> {
    let bound = timeout
        .checked_add(Duration::from_secs(10))
        .and_then(|bound| Instant::now().checked_add(bound))
        .filter(|_| !timeout.is_zero())
        .ok_or_else(|| process_err!(InvalidTimeout, "background startup timeout is invalid"))?;
    platform::detach(command);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| process_err!(Io, "master executable could not start", error))?;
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
    if !status.success() {
        return Err(process_err!(
            Startup,
            "background master startup failed; check the master log"
        ));
    }
    let mut output = String::new();
    if let Some(stdout) = child.stdout.take() {
        stdout
            .take(16 * 1024)
            .read_to_string(&mut output)
            .map_err(|error| process_err!(Io, "master pairing output could not be read", error))?;
    }
    let uri = output.trim();
    if !uri.starts_with("tau://pair?") || uri.lines().count() != 1 || output.len() >= 16 * 1024 {
        return Err(process_err!(Startup, "master pairing output is invalid"));
    }
    Ok(uri.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zero_timeout_never_launches() {
        let error = run(
            &mut Command::new("missing-master-executable"),
            Duration::ZERO,
        )
        .unwrap_err();
        assert_eq!(error.kind(), crate::ErrorKind::InvalidTimeout);
    }
    #[test]
    fn missing_executable_preserves_io_source() {
        let error = run(
            &mut Command::new("missing-tau-master-executable"),
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert_eq!(error.kind(), crate::ErrorKind::Io);
        assert!(std::error::Error::source(&error).is_some());
    }
}
