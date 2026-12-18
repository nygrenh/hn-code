//! Blocking bridge to the master executable's background controller.
use crate::prelude::*;

use std::{path::Path, process::Command, time::Duration};

use crate::{exec, local::LocalMaster};

/// Starts or reuses a persistent local master and returns a single-use pairing URI.
///
/// The first start picks a free loopback port and stores it in the data directory's
/// `master.toml`; later starts reuse it. Blocks until readiness for `timeout`, plus a
/// cleanup margin. Async callers must run this in a blocking pool and await its
/// completion: it has no cancellation point. A successful master intentionally survives
/// the caller. A failed startup kills and reaps the newly started master; an existing
/// master is left running and only a new invite is minted. The executable is resolved
/// beside the caller, then on PATH. Logs are appended under the data directory by the
/// master (see [`crate::master_log_path`]).
///
/// # Errors
///
/// `InvalidTimeout` for a zero or unrepresentable bound, `Io` for process or output
/// failures, `Startup` when the master refuses or fails to start (the message carries
/// its cause, such as a taken port or a data directory path that is too long, and the
/// log path), `Timeout` if it stalls. Data directory initialization and an expiring
/// unused invite can remain on error.
///
/// # Panics
///
/// Does not intentionally panic.
pub fn start_background_master(data_dir: &Path, timeout: Duration) -> Result<String, Error> {
    LocalMaster::locate()
        .start_background(data_dir, timeout, InviteRequest::Mint)?
        .ok_or_else(|| process_err!(Startup, "master pairing output is invalid"))
}

/// Whether a background start also mints a pairing invite.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InviteRequest {
    /// Mint a single-use pairing URI and return it.
    Mint,
    /// Mint nothing; the start returns no URI.
    None,
}

impl LocalMaster {
    /// Starts or reuses the local master of `data_dir`; see [`start_background_master`],
    /// whose contract applies unchanged. Returns a pairing URI exactly when `invite` is
    /// [`InviteRequest::Mint`].
    ///
    /// # Errors
    ///
    /// As [`start_background_master`].
    ///
    /// # Panics
    ///
    /// Does not intentionally panic.
    pub fn start_background(
        &self,
        data_dir: &Path,
        timeout: Duration,
        invite: InviteRequest,
    ) -> Result<Option<String>, Error> {
        let mut command = Command::new(self.executable());
        command.arg("--data-dir").arg(data_dir).arg("background");
        if invite == InviteRequest::Mint {
            command.arg("--invite");
        }
        command
            .arg("--timeout-ms")
            .arg(timeout.as_millis().to_string());
        let finished = exec::run(&mut command, timeout)?;
        if !finished.status.success() {
            let message = finished.cause().unwrap_or_else(|| {
                format!(
                    "the master did not start; see {}",
                    crate::master_log_path(data_dir).display()
                )
            });
            if message.contains(crate::STALE_DATA_MESSAGE) {
                return Err(process_err!(StaleData, message));
            }
            return Err(process_err!(Startup, message));
        }
        let uri = finished.stdout.trim();
        if invite == InviteRequest::None {
            return Ok(None);
        }
        if !uri.starts_with("hn-code://pair?") || uri.lines().count() != 1 {
            return Err(process_err!(Startup, "master pairing output is invalid"));
        }
        Ok(Some(uri.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zero_timeout_never_launches() {
        let error = exec::run(
            &mut Command::new("missing-master-executable"),
            Duration::ZERO,
        )
        .map(|_| ())
        .unwrap_err();
        assert_eq!(error.kind(), crate::ErrorKind::InvalidTimeout);
    }
    #[test]
    fn missing_executable_preserves_io_source() {
        let error = LocalMaster::at("missing-hn-code-master-executable")
            .start_background(
                Path::new("data"),
                Duration::from_secs(1),
                InviteRequest::Mint,
            )
            .unwrap_err();
        assert_eq!(error.kind(), crate::ErrorKind::Io);
        assert!(std::error::Error::source(&error).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_start_surfaces_the_masters_own_cause() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("hn-code-process-base-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake-master");
        std::fs::write(
            &script,
            "#!/bin/sh\necho 'hn-code-master: port 9 is already in use (config)' >&2\nexit 2\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let error = LocalMaster::at(&script)
            .start_background(&dir, Duration::from_secs(5), InviteRequest::Mint)
            .unwrap_err();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(error.kind(), crate::ErrorKind::Startup);
        assert_eq!(error.to_string(), "port 9 is already in use");
    }

    #[cfg(unix)]
    #[test]
    fn a_stale_data_cause_is_its_own_kind() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("hn-code-process-base-stale-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake-master");
        let body = format!(
            "#!/bin/sh\necho 'hn-code-master: the master exited during startup: {}; see x (runtime)' >&2\nexit 1\n",
            crate::STALE_DATA_MESSAGE
        );
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let error = LocalMaster::at(&script)
            .start_background(&dir, Duration::from_secs(5), InviteRequest::None)
            .unwrap_err();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(error.kind(), crate::ErrorKind::StaleData);
    }

    #[cfg(unix)]
    #[test]
    fn no_invite_request_passes_no_flag_and_returns_no_uri() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("hn-code-process-base-noinv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake-master");
        // Fails when `--invite` is passed.
        std::fs::write(
            &script,
            "#!/bin/sh\nfor a in \"$@\"; do [ \"$a\" = --invite ] && exit 2; done\nexit 0\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let none = LocalMaster::at(&script).start_background(
            &dir,
            Duration::from_secs(5),
            InviteRequest::None,
        );
        let mint = LocalMaster::at(&script).start_background(
            &dir,
            Duration::from_secs(5),
            InviteRequest::Mint,
        );
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(none.unwrap(), None);
        assert_eq!(mint.unwrap_err().kind(), crate::ErrorKind::Startup);
    }
}
