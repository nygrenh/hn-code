//! `hn-code master start|stop|status`: the local master process of one data directory.
use crate::prelude::*;

use process_base::{InviteRequest, LocalMaster, LocalMasterStatus, RunningMaster, StopOutcome};
use serde_json::{Value, json};

use crate::args::{MasterCommand, MasterStart, MasterTarget};
use crate::client::{blocking, is_loopback};
use crate::config::Settings;
use crate::output;

/// Runs one `hn-code master` subcommand.
///
/// # Errors
///
/// [`ErrorKind::Config`] when `hn-code-master` is missing or no data directory can be
/// derived, [`ErrorKind::Timeout`] when the master stalls, [`ErrorKind::Runtime`]
/// when it fails to start, stop or report.
pub(super) async fn run(
    settings: &Settings,
    command: MasterCommand,
    json: bool,
) -> Result<Exit, Error> {
    match command {
        MasterCommand::Start(args) => start(settings, args, json).await,
        MasterCommand::Stop(target) => stop(target, json).await,
        MasterCommand::Status(target) => status(settings, target, json).await,
    }
}

async fn status(settings: &Settings, target: MasterTarget, json: bool) -> Result<Exit, Error> {
    let data_dir = resolve_dir(target.data_dir)?;
    let state = {
        let data_dir = data_dir.clone();
        blocking(move || {
            LocalMaster::locate()
                .status(&data_dir)
                .map_err(control_error)
        })
        .await?
    };
    match state {
        LocalMasterStatus::Running(master) => {
            let name = registered_name(settings, &master).await;
            report_running(&master, &data_dir, name.as_deref(), json, None)?;
        }
        LocalMasterStatus::Stopped => {
            let log = process_base::master_log_path(&data_dir);
            if json {
                output::json_line(&json!({
                    "state": "stopped",
                    "data_dir": data_dir,
                    "log": log,
                }))?;
            } else {
                output::line("The local master is not running.")?;
                output::line(&format!("Data directory: {}", data_dir.display()))?;
                output::line("Start it with `hn-code master start`.")?;
            }
        }
    }
    Ok(Exit::Success)
}

async fn start(settings: &Settings, args: MasterStart, json: bool) -> Result<Exit, Error> {
    let data_dir = resolve_dir(args.target.data_dir)?;
    let timeout = settings.timeout();
    let invite = args.invite;
    let (master, started, link) = {
        let data_dir = data_dir.clone();
        blocking(move || {
            let local = LocalMaster::locate();
            let before = local.status(&data_dir).map_err(control_error)?;
            if let (LocalMasterStatus::Running(master), false) = (&before, invite) {
                return Ok((master.clone(), false, None));
            }
            let request = if invite {
                InviteRequest::Mint
            } else {
                InviteRequest::None
            };
            let link = local
                .start_background(&data_dir, timeout, request)
                .map_err(control_error)?
                .map(zeroize::Zeroizing::new);
            let started = matches!(before, LocalMasterStatus::Stopped);
            match local.status(&data_dir).map_err(control_error)? {
                LocalMasterStatus::Running(master) => {
                    Ok((master, started, link.map(|link| link.to_string())))
                }
                LocalMasterStatus::Stopped => Err(cli_err!(
                    Runtime,
                    format!(
                        "the master stopped right after starting; see {}",
                        process_base::master_log_path(&data_dir).display()
                    )
                )),
            }
        })
        .await?
    };
    let name = registered_name(settings, &master).await;
    report_running(
        &master,
        &data_dir,
        name.as_deref(),
        json,
        Some((started, link)),
    )?;
    Ok(Exit::Success)
}

async fn stop(target: MasterTarget, json: bool) -> Result<Exit, Error> {
    let data_dir = resolve_dir(target.data_dir)?;
    let outcome =
        blocking(move || LocalMaster::locate().stop(&data_dir).map_err(control_error)).await?;
    match outcome {
        StopOutcome::Stopped { pid } => {
            if json {
                output::json_line(&json!({ "state": "stopped", "pid": pid }))?;
            } else {
                output::line("The local master has stopped.")?;
            }
        }
        StopOutcome::NotRunning => {
            if json {
                output::json_line(&json!({ "state": "not_running" }))?;
            } else {
                output::line("The local master was not running; nothing to stop.")?;
            }
        }
    }
    Ok(Exit::Success)
}

/// Prints a running master; `start` is `(started now, pairing link)` after a start.
fn report_running(
    master: &RunningMaster,
    data_dir: &std::path::Path,
    name: Option<&str>,
    json: bool,
    start: Option<(bool, Option<String>)>,
) -> Result<(), Error> {
    let address = format!("ws://{}", master.listen());
    let link = start.as_ref().and_then(|(_, link)| link.as_deref());
    if json {
        let mut value = json!({
            "state": "running",
            "pid": master.pid(),
            "address": address,
            "version": master.version(),
            "log": master.log(),
            "data_dir": data_dir,
            "registered_as": name,
        });
        if let (Some((started, _)), Some(object)) = (&start, value.as_object_mut()) {
            object.insert("started".to_owned(), Value::Bool(*started));
        }
        if let (Some(link), Some(object)) = (link, value.as_object_mut()) {
            object.insert("invite".to_owned(), Value::String(link.to_owned()));
        }
        return output::json_line(&value);
    }
    let headline = match &start {
        Some((true, _)) => "The local master is running now.",
        Some((false, _)) => "The local master is already running.",
        None => "The local master is running.",
    };
    output::line(headline)?;
    output::line(&format!("Address: {address}"))?;
    if let Some(pid) = master.pid() {
        output::line(&format!("Process: {pid}"))?;
    }
    output::line(&format!("Version: {}", master.version()))?;
    output::line(&format!("Data directory: {}", data_dir.display()))?;
    output::line(&format!("Log: {}", master.log().display()))?;
    if let Some(name) = name {
        output::line(&format!("Registered here as \"{name}\"."))?;
    }
    if let Some(link) = link {
        output::line(&format!("Pairing link: {link}"))?;
    }
    Ok(())
}

/// The label of the registered master on this master's loopback port, if any.
async fn registered_name(settings: &Settings, master: &RunningMaster) -> Option<String> {
    let port = format!(":{}", master.listen().port());
    let records = super::masters::registry(settings).await.ok()?;
    records.into_iter().find_map(|record| {
        record
            .endpoints
            .iter()
            .any(|endpoint| {
                is_loopback(endpoint) && endpoint.trim_end_matches('/').ends_with(&port)
            })
            .then_some(record.label)
    })
}

/// Human wording of a process-base failure.
fn control_error(error: process_base::Error) -> Error {
    let mut cause: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(&error);
    while let Some(inner) = cause {
        if inner
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
        {
            return cli_err!(
                Config,
                "hn-code-master not found; install it next to hn-code or on PATH",
                error
            );
        }
        cause = inner.source();
    }
    match error.kind() {
        process_base::ErrorKind::Timeout => {
            cli_err!(Timeout, "the local master did not answer in time", error)
        }
        process_base::ErrorKind::Io => {
            cli_err!(Config, "hn-code-master could not be run", error)
        }
        _ => {
            let message = error.message().to_owned();
            cli_err!(Runtime, message, error)
        }
    }
}

/// `--data-dir` or `HN_CODE_DATA_DIR`, else the master's default directory.
fn resolve_dir(explicit: Option<std::path::PathBuf>) -> Result<std::path::PathBuf, Error> {
    match explicit.filter(|path| !path.as_os_str().is_empty()) {
        Some(path) => std::path::absolute(path)
            .map_err(|error| cli_err!(Config, "data directory path is invalid", error)),
        None => process_base::default_master_data_dir().map_err(|error| {
            let message = error.message().to_owned();
            cli_err!(Config, message, error)
        }),
    }
}
