//! Local master lifecycle: who holds the data directory, `status` and `stop`.
use crate::prelude::*;

use std::{
    fs::{File, TryLockError},
    io::ErrorKind as IoKind,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use master_endpoint::{admin_socket_path, request_revoke};
use master_runtime::DataDir;
use observe_base::tracing::{error, warn};

use crate::config::Settings;

/// The lock file the running master holds; it contains the master's pid.
const LOCK_FILE: &str = "master.lock";
/// Created by `stop`; the running master shuts down when it sees it.
const STOP_FILE: &str = "stop.request";
/// The address the running master bound; written at start, removed at exit.
const ADDR_FILE: &str = "master.addr";
/// Pause between lock checks while stopping a master.
const POLL: Duration = Duration::from_millis(100);
/// Pause between a running master's looks at its own directory.
const WATCH: Duration = Duration::from_millis(200);

/// Who holds the data directory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Holder {
    Free,
    /// A master runs; its pid when the lock file shows it.
    Running(Option<u32>),
}

/// The master log under the data directory.
pub(crate) fn log_path(data_dir: &Path) -> PathBuf {
    data_dir.join("logs").join("master.log")
}

/// Checks `master.lock` without creating it. Blocking.
///
/// # Errors
///
/// `DataDir` when the lock file cannot be opened or probed.
pub(crate) fn holder(data_dir: &Path) -> Result<Holder, Error> {
    let path = data_dir.join(LOCK_FILE);
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == IoKind::NotFound => return Ok(Holder::Free),
        Err(error) => return Err(master_err!(DataDir, "master lock cannot be read", error)),
    };
    match file.try_lock_shared() {
        Ok(()) => Ok(Holder::Free),
        Err(TryLockError::WouldBlock) => {
            // Windows refuses reads of a locked file; the pid is then unknown.
            let pid = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| text.trim().parse().ok());
            Ok(Holder::Running(pid))
        }
        Err(TryLockError::Error(error)) => {
            Err(master_err!(DataDir, "master lock cannot be checked", error))
        }
    }
}

/// The human line for a failed start because a master already holds `data_dir`.
pub(crate) fn locked_message(data_dir: &Path, reset: bool) -> String {
    let pid = match holder(data_dir) {
        Ok(Holder::Running(Some(pid))) => format!(" (pid {pid})"),
        _ => String::new(),
    };
    let dir = data_dir.display();
    if reset {
        format!("a master{pid} is running on {dir}; stop it first with `hn-code-master stop`")
    } else {
        format!(
            "a master{pid} already runs on {dir}; stop it first with `hn-code-master stop`, \
             or pair a client with `hn-code-master invite`"
        )
    }
}

/// Whether the paths under `dir` are surely still this master's. Blocking.
fn is_ours(dir: &DataDir) -> bool {
    matches!(dir.holds_lock_path(), Ok(true))
}

/// Records the address the master bound. Blocking.
pub(crate) fn write_listen(dir: &DataDir, address: std::net::SocketAddr) {
    if !is_ours(dir) {
        return;
    }
    // Status falls back to the configured address when this cannot be written.
    match std::fs::write(dir.root().join(ADDR_FILE), address.to_string()) {
        Ok(()) | Err(_) => {}
    }
}

/// Removes the recorded address. Blocking.
pub(crate) fn clear_listen(dir: &DataDir) {
    if !is_ours(dir) {
        return;
    }
    match std::fs::remove_file(dir.root().join(ADDR_FILE)) {
        Ok(()) | Err(_) => {}
    }
}

fn read_listen(data_dir: &Path) -> Option<std::net::SocketAddr> {
    std::fs::read_to_string(data_dir.join(ADDR_FILE))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Removes a leftover stop request. Blocking.
pub(crate) fn clear_stop_request(data_dir: &Path) {
    // Absent is the normal case; a stuck file only delays the next stop request.
    match std::fs::remove_file(data_dir.join(STOP_FILE)) {
        Ok(()) | Err(_) => {}
    }
}

/// Resolves with [`ErrorKind::DataDirLost`] once `dir` is no longer the directory at its
/// path. A failed look is no loss; it is repeated.
pub(crate) async fn directory_lost(dir: &DataDir) -> Error {
    let mut warned = false;
    loop {
        tokio::time::sleep(WATCH).await;
        let probe = dir.clone();
        match tokio::task::spawn_blocking(move || probe.holds_lock_path()).await {
            Ok(Ok(true)) => warned = false,
            Ok(Ok(false)) => {
                let data = dir.root().display();
                error!(%data, "data directory moved, deleted or replaced; stopping without touching it");
                return master_err!(
                    DataDirLost,
                    format!("{data} was moved, deleted or replaced while the master ran on it")
                );
            }
            Ok(Err(error)) if !warned => {
                warned = true;
                warn!(error = %error, "data directory cannot be checked; still running");
            }
            Ok(Err(_)) | Err(_) => {}
        }
    }
}

/// Resolves when `stop` asked this master to shut down; consumes the request, but never
/// one meant for another master at the same path.
pub(crate) async fn stop_requested(dir: &DataDir) {
    let path = dir.root().join(STOP_FILE);
    loop {
        tokio::time::sleep(WATCH).await;
        let (probe, dir) = (path.clone(), dir.clone());
        let seen = tokio::task::spawn_blocking(move || {
            probe.exists() && is_ours(&dir) && std::fs::remove_file(&probe).is_ok()
        })
        .await;
        if matches!(seen, Ok(true)) {
            return;
        }
    }
}

/// Describes the master of the data directory.
///
/// # Errors
///
/// `DataDir` when the lock cannot be checked, `Runtime` when the check task fails.
pub(crate) async fn status(settings: &Settings, porcelain: bool) -> Result<String, Error> {
    let dir = settings.data_dir().to_path_buf();
    let (found, bound) =
        tokio::task::spawn_blocking(move || holder(&dir).map(|found| (found, read_listen(&dir))))
            .await
            .map_err(|error| master_err!(Runtime, "status task failed", error))??;
    let data = settings.data_dir().display();
    let log = log_path(settings.data_dir());
    let listen = bound.unwrap_or_else(|| settings.listen());
    let version = env!("CARGO_PKG_VERSION");
    Ok(match (found, porcelain) {
        (Holder::Free, true) => String::from("state=stopped\n"),
        (Holder::Free, false) => format!("no master is running on {data}\n"),
        (Holder::Running(pid), true) => {
            let pid = pid.map(|pid| format!("pid={pid}\n")).unwrap_or_default();
            format!(
                "state=running\n{pid}listen={listen}\nversion={version}\nlog={}\n",
                log.display()
            )
        }
        (Holder::Running(pid), false) => {
            let pid = pid.map(|pid| format!(" (pid {pid})")).unwrap_or_default();
            format!(
                "master running{pid}, listening on {listen}\n  data: {data}\n  log: {}\n",
                log.display()
            )
        }
    })
}

/// Asks the running master to shut down and waits until it released the data directory.
///
/// # Errors
///
/// `DataDir` when the lock or the request file fails, `Timeout` when the master is
/// still running after `timeout`, `Runtime` when the wait task fails.
pub(crate) async fn stop(
    settings: &Settings,
    timeout: Duration,
    porcelain: bool,
) -> Result<String, Error> {
    let dir = settings.data_dir().to_path_buf();
    let stopped = tokio::task::spawn_blocking(move || stop_blocking(&dir, timeout))
        .await
        .map_err(|error| master_err!(Runtime, "stop task failed", error))??;
    let data = settings.data_dir().display();
    Ok(match (stopped, porcelain) {
        (None, true) => String::from("state=not-running\n"),
        (None, false) => format!("no master is running on {data}\n"),
        (Some(pid), true) => {
            let pid = pid.map(|pid| format!("pid={pid}\n")).unwrap_or_default();
            format!("state=stopped\n{pid}")
        }
        (Some(pid), false) => {
            let pid = pid.map(|pid| format!(" (pid {pid})")).unwrap_or_default();
            format!("master stopped{pid}\n")
        }
    })
}

/// `None` when nothing ran, else the stopped master's pid.
fn stop_blocking(data_dir: &Path, timeout: Duration) -> Result<Option<Option<u32>>, Error> {
    let Holder::Running(pid) = holder(data_dir)? else {
        return Ok(None);
    };
    std::fs::write(data_dir.join(STOP_FILE), b"")
        .map_err(|error| master_err!(DataDir, "stop request cannot be written", error))?;
    let deadline = Instant::now() + timeout;
    while holder(data_dir)? != Holder::Free {
        if Instant::now() >= deadline {
            clear_stop_request(data_dir);
            return Err(master_err!(
                Timeout,
                format!(
                    "the master did not stop in time; see {}",
                    log_path(data_dir).display()
                )
            ));
        }
        std::thread::sleep(POLL);
    }
    Ok(Some(pid))
}

/// Refuses a data directory whose admin socket path the platform cannot bind.
pub(crate) async fn check_admin_path(data_dir: &Path) -> Result<(), Error> {
    let socket = admin_socket_path(data_dir);
    match request_revoke(&socket, probe_device()?, Instant::now()).await {
        Err(error)
            if error.kind()
                == (master_endpoint::ErrorKind::Invalid {
                    field: "admin_socket",
                }) =>
        {
            Err(master_err!(
                Config,
                format!(
                    "the data directory path is too long for the master's admin socket; \
                     use a shorter one (now {}): {}",
                    socket.as_os_str().len(),
                    data_dir.display()
                ),
                error
            ))
        }
        _ => Ok(()),
    }
}

/// A device id that no master knows; asking for it proves the admin socket answers.
pub(crate) fn probe_device() -> Result<id_base::DeviceId, Error> {
    "0".repeat(64)
        .parse()
        .map_err(|error| master_err!(Runtime, "readiness probe id is invalid", error))
}
