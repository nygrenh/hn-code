//! Persistent master startup with bounded admin readiness.
use crate::prelude::*;

use std::{
    net::SocketAddr,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use master_endpoint::{admin_socket_path, request_invite, request_revoke};

use crate::{
    compose::{self, Pool},
    config::Settings,
    control::{self, Holder},
};

mod failure;
mod listen;
mod platform;

/// What `start` found or did.
#[derive(Debug)]
pub(crate) struct Started {
    pub(crate) already_running: bool,
    pub(crate) pid: Option<u32>,
    pub(crate) listen: SocketAddr,
    /// The pairing link, when one was asked for.
    pub(crate) link: Option<String>,
}

impl Started {
    /// The human status line printed on stderr.
    pub(crate) fn summary(&self, settings: &Settings) -> String {
        let pid = self
            .pid
            .map(|pid| format!(" (pid {pid})"))
            .unwrap_or_default();
        let log = control::log_path(settings.data_dir());
        let state = if self.already_running {
            "already running"
        } else {
            "started"
        };
        let next = if self.link.is_some() {
            ""
        } else {
            "; pair a client with `tau-master invite`"
        };
        format!(
            "tau-master {state}{pid}, listening on {}{next}\nlog: {}",
            self.listen,
            log.display()
        )
    }
}

/// Starts a detached master unless one already runs on the data directory, waits until
/// its admin socket answers, and optionally mints a pairing link.
///
/// # Errors
///
/// `Usage` for an invalid timeout, `Config` for a taken port or a data directory too
/// long for the admin socket, `Runtime` when the master exits during startup (the
/// message carries its last error and the log path), `Timeout` when it is not ready in
/// time, plus data directory errors.
pub(crate) async fn start(
    settings: &Settings,
    timeout: Duration,
    invite: bool,
) -> Result<Started, Error> {
    let mut signals = crate::serve::Signals::install()?;
    let deadline = Instant::now()
        .checked_add(timeout)
        .filter(|_| !timeout.is_zero())
        .ok_or_else(|| master_err!(Usage, "background startup timeout is invalid"))?;
    check_admin_path(settings.data_dir()).await?;
    let pool = Pool::new();
    let opened = compose::open_data_dir(&pool, settings.data_dir()).await;
    pool.close().await;
    let (mut child, listen, mark) = match opened {
        Ok(dir) => {
            drop(dir);
            let owned = settings.clone();
            let (child, listen, mark) = tokio::task::spawn_blocking(move || {
                let listen = listen::choose(&owned)?;
                let mark = failure::LogMark::new(&control::log_path(owned.data_dir()));
                spawn(&owned, listen).map(|child| (child, listen, mark))
            })
            .await
            .map_err(|error| master_err!(Runtime, "background launch task failed", error))??;
            (Some(child), listen, mark)
        }
        Err(error) if matches!(error.kind(), ErrorKind::DataDirLocked) => (
            None,
            settings.listen(),
            failure::LogMark::new(&control::log_path(settings.data_dir())),
        ),
        Err(error) => return Err(error),
    };
    let already_running = child.is_none();
    let result = tokio::select! {
        result = ready(settings, deadline, &mut child, &mark) => result,
        () = signals.wait() => Err(master_err!(Runtime, "background startup interrupted")),
    };
    let link = match result {
        Ok(()) if invite => request_link(settings.data_dir(), deadline).await.map(Some),
        Ok(()) => Ok(None),
        Err(error) => Err(error),
    };
    let link = match link {
        Ok(link) => link,
        Err(error) => {
            if let Some(child) = child {
                reap(child).await?;
            }
            return Err(error);
        }
    };
    let data_dir = settings.data_dir().to_path_buf();
    let pid = tokio::task::spawn_blocking(move || control::holder(&data_dir))
        .await
        .map_err(|error| master_err!(Runtime, "status task failed", error))?
        .ok()
        .and_then(|holder| match holder {
            Holder::Running(pid) => pid,
            Holder::Free => None,
        });
    // On success the process is deliberately independent, with no inherited streams.
    Ok(Started {
        already_running,
        pid,
        listen,
        link,
    })
}

async fn reap(mut child: Child) -> Result<(), Error> {
    tokio::task::spawn_blocking(move || {
        if child
            .try_wait()
            .map_err(|error| master_err!(Runtime, "background master state unavailable", error))?
            .is_none()
        {
            child
                .kill()
                .map_err(|error| master_err!(Runtime, "background master could not stop", error))?;
        }
        child.wait().map_err(|error| {
            master_err!(Runtime, "background master could not be reaped", error)
        })?;
        Ok::<_, Error>(())
    })
    .await
    .map_err(|error| master_err!(Runtime, "background cleanup task failed", error))?
}

/// Refuses a data directory whose admin socket path the platform cannot bind.
async fn check_admin_path(data_dir: &Path) -> Result<(), Error> {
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
fn probe_device() -> Result<id_base::DeviceId, Error> {
    "0".repeat(64)
        .parse()
        .map_err(|error| master_err!(Runtime, "readiness probe id is invalid", error))
}

async fn request_link(data_dir: &Path, deadline: Instant) -> Result<String, Error> {
    let socket = admin_socket_path(data_dir);
    request_invite(&socket, "local setup", Duration::from_secs(600), deadline)
        .await
        .map(|link| link.as_uri().to_owned())
        .map_err(|error| Error::endpoint(error, "pairing link could not be created"))
}

/// Waits until the admin socket answers; fails as soon as the master exits.
async fn ready(
    settings: &Settings,
    deadline: Instant,
    child: &mut Option<Child>,
    mark: &failure::LogMark,
) -> Result<(), Error> {
    let socket = admin_socket_path(settings.data_dir());
    let log = control::log_path(settings.data_dir());
    let probe = probe_device()?;
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(master_err!(
                Timeout,
                format!(
                    "the master did not become ready in time; see {}",
                    log.display()
                )
            ));
        }
        let attempt = deadline.min(now + Duration::from_millis(250));
        // Any answer, a refusal included, proves the admin socket is serving.
        match request_revoke(&socket, probe, attempt).await {
            Ok(_) => return Ok(()),
            Err(error) if matches!(error.kind(), master_endpoint::ErrorKind::Admin) => {
                return Ok(());
            }
            Err(_) => {}
        }
        if let Some(process) = child.as_mut()
            && let Some(status) = process.try_wait().map_err(|error| {
                master_err!(Runtime, "background master state unavailable", error)
            })?
        {
            if status.code() == Some(3) {
                // A concurrent starter won the directory lock; wait for its admin socket.
                *child = None;
            } else {
                return Err(master_err!(Runtime, failure::exited(mark, &log)));
            }
        }
        tokio::time::sleep_until(tokio::time::Instant::from_std(
            deadline.min(Instant::now() + Duration::from_millis(50)),
        ))
        .await;
    }
}

fn spawn(settings: &Settings, listen: SocketAddr) -> Result<Child, Error> {
    let log_path = control::log_path(settings.data_dir());
    if let Some(logs) = log_path.parent() {
        std::fs::create_dir_all(logs).map_err(|error| {
            master_err!(DataDir, "master log directory could not be created", error)
        })?;
    }
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|error| master_err!(DataDir, "master log could not be opened", error))?;
    let executable = std::env::current_exe()
        .map_err(|error| master_err!(Runtime, "master executable path unavailable", error))?;
    let mut command = Command::new(executable);
    command
        .arg("serve")
        .arg("--data-dir")
        .arg(settings.data_dir())
        .arg("--listen")
        .arg(listen.to_string());
    command.arg("--name").arg(settings.name().as_str());
    for endpoint in settings.advertised_for_background() {
        command.arg("--endpoint").arg(endpoint);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log))
        .env_remove("TAU_LOG_FILE");
    platform::detach(&mut command);
    command
        .spawn()
        .map_err(|error| master_err!(Runtime, "background master could not start", error))
}
