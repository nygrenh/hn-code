//! Persistent master startup with bounded admin readiness.
use crate::prelude::*;

use crate::{
    compose::{self, Pool},
    config::Settings,
};
use master_endpoint::{admin_socket_path, request_invite};
use std::{
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

mod platform;

pub(crate) async fn start(settings: Settings, timeout: Duration) -> Result<String, Error> {
    let mut signals = crate::serve::Signals::install()?;
    let deadline = Instant::now()
        .checked_add(timeout)
        .filter(|_| !timeout.is_zero())
        .ok_or_else(|| master_err!(Usage, "background startup timeout is invalid"))?;
    let pool = Pool::new();
    let opened = compose::open_data_dir(&pool, settings.data_dir()).await;
    pool.close().await;
    let mut child = match opened {
        Ok(dir) => {
            if Instant::now() >= deadline {
                return Err(master_err!(
                    Timeout,
                    "background master startup deadline elapsed"
                ));
            }
            drop(dir);
            let settings = settings.clone();
            Some(
                tokio::task::spawn_blocking(move || spawn(&settings))
                    .await
                    .map_err(|error| {
                        master_err!(Runtime, "background launch task failed", error)
                    })??,
            )
        }
        Err(error) if matches!(error.kind(), ErrorKind::DataDirLocked) => None,
        Err(error) => return Err(error),
    };
    let result = tokio::select! {
        result = ready(&settings, deadline, &mut child) => result,
        () = signals.wait() => Err(master_err!(Runtime, "background startup interrupted")),
    };
    if result.is_err()
        && let Some(mut child) = child
    {
        tokio::task::spawn_blocking(move || {
            if child
                .try_wait()
                .map_err(|error| {
                    master_err!(Runtime, "background master state unavailable", error)
                })?
                .is_none()
            {
                child.kill().map_err(|error| {
                    master_err!(Runtime, "background master could not stop", error)
                })?;
            }
            child.wait().map_err(|error| {
                master_err!(Runtime, "background master could not be reaped", error)
            })?;
            Ok::<_, Error>(())
        })
        .await
        .map_err(|error| master_err!(Runtime, "background cleanup task failed", error))??;
    }
    // On success the process is deliberately independent, with no inherited streams.
    result
}

async fn ready(
    settings: &Settings,
    deadline: Instant,
    child: &mut Option<Child>,
) -> Result<String, Error> {
    let socket = admin_socket_path(settings.data_dir());
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(master_err!(
                Timeout,
                "background master did not become ready; check the master log"
            ));
        }
        let attempt = deadline.min(now + Duration::from_millis(250));
        if let Ok(link) =
            request_invite(&socket, "local setup", Duration::from_secs(600), attempt).await
        {
            return Ok(link.as_uri().to_owned());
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
                return Err(master_err!(
                    Runtime,
                    "background master exited during startup; check the master log"
                ));
            }
        }
        tokio::time::sleep_until(tokio::time::Instant::from_std(
            deadline.min(Instant::now() + Duration::from_millis(50)),
        ))
        .await;
    }
}

fn spawn(settings: &Settings) -> Result<Child, Error> {
    let logs = settings.data_dir().join("logs");
    std::fs::create_dir_all(&logs).map_err(|error| {
        master_err!(DataDir, "master log directory could not be created", error)
    })?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(logs.join("master.log"))
        .map_err(|error| master_err!(DataDir, "master log could not be opened", error))?;
    let executable = std::env::current_exe()
        .map_err(|error| master_err!(Runtime, "master executable path unavailable", error))?;
    let mut command = Command::new(executable);
    command
        .arg("serve")
        .arg("--data-dir")
        .arg(settings.data_dir())
        .arg("--listen")
        .arg(settings.background_listen().to_string());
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
