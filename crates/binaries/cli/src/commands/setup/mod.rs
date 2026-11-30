//! Guided setup: full-screen wizards on `tau-tui-wizard`, plus the scripted `--non-interactive` mode.
use crate::prelude::*;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use client_state::re_exports::SessionId;
use tui_wizard::Outcome;
use zeroize::Zeroizing;

use crate::args::SetupArgs;
use crate::client::{blocking, is_loopback};
use crate::commands::masters;
use crate::config::{Settings, default_device_name};
use crate::output;
use crate::secret::read_secret;
use driver::run_on_terminal;
use flow::{Inputs, Kind, MasterChoice, Shared};
use host::SetupHost;
use ops::{ClientOps, Ops};

pub(super) use driver::interactive;

mod driver;
mod facts;
mod flow;
mod headless;
mod host;
mod ops;

#[cfg(test)]
mod tests;

/// The wizards besides `tau setup` and `tau profiles setup`.
#[derive(Clone, Copy, Debug)]
pub(super) enum Wizard {
    Project,
    Session,
    Invite,
    Policy(Option<SessionId>),
}

/// `tau setup`: the guided first run, or the scripted run with `--non-interactive`.
///
/// # Errors
///
/// [`ErrorKind::Usage`] without a terminal or for flags that do not add up;
/// [`ErrorKind::Interrupted`] when the user cancels; connection and request failures.
pub(super) async fn run(settings: &Settings, args: SetupArgs) -> Result<Exit, Error> {
    if args.non_interactive {
        return scripted(settings, args).await;
    }
    launch(settings, Kind::FirstRun, args.data_dir, None).await
}

/// The first run of bare `tau` on a machine with nothing set up.
///
/// # Errors
///
/// As [`run`].
pub(super) async fn first_run(
    settings: &Settings,
    data_dir: Option<PathBuf>,
) -> Result<Exit, Error> {
    launch(settings, Kind::FirstRun, data_dir, None).await
}

/// Whether the registered master that bare `tau` would use lacks a model, a
/// project or a session. An unreachable or ambiguous master is not "missing":
/// the chat UI reports that itself.
pub(super) async fn missing(settings: &Settings, data_dir: Option<PathBuf>) -> bool {
    let Ok(data_dir) = local_data_dir(data_dir) else {
        return false;
    };
    let Ok(masters) = master_choices(settings, &data_dir).await else {
        return false;
    };
    let chosen = match (settings.master(), masters.as_slice()) {
        (Some(wanted), _) => masters
            .iter()
            .find(|master| master.label == wanted || master.key.starts_with(wanted)),
        (None, [only]) => Some(only),
        _ => None,
    };
    let Some(chosen) = chosen.filter(|master| !master.local_down) else {
        return false;
    };
    let mut ops = ClientOps::new(settings.clone(), data_dir);
    let facts = ops.open(&chosen.key).await;
    ops.shutdown().await;
    facts.is_ok_and(|facts| {
        facts.profiles.is_empty() || facts.projects.is_empty() || facts.sessions.is_empty()
    })
}

/// `tau profiles setup`.
///
/// # Errors
///
/// As [`run`].
pub(super) async fn profile(settings: &Settings) -> Result<Exit, Error> {
    launch(settings, Kind::Profile, None, None).await
}

/// The project, session, invite and policy wizards.
///
/// # Errors
///
/// As [`run`].
pub(super) async fn wizard(settings: &Settings, wizard: Wizard) -> Result<Exit, Error> {
    let (kind, session) = match wizard {
        Wizard::Project => (Kind::Project, None),
        Wizard::Session => (Kind::Session, None),
        Wizard::Invite => (Kind::Invite, None),
        Wizard::Policy(session) => (Kind::Policy, session),
    };
    launch(settings, kind, None, session).await
}

/// The local master's data directory: `--data-dir`, else the master's own default.
fn local_data_dir(explicit: Option<PathBuf>) -> Result<PathBuf, Error> {
    match explicit.filter(|path| !path.as_os_str().is_empty()) {
        Some(path) => std::path::absolute(path)
            .map_err(|error| cli_err!(Config, "data directory path is invalid", error)),
        None => process_base::default_master_data_dir().map_err(|error| {
            let message = error.message().to_owned();
            cli_err!(Config, message, error)
        }),
    }
}

/// The registered masters, each marked when it runs here and is stopped.
async fn master_choices(settings: &Settings, data_dir: &Path) -> Result<Vec<MasterChoice>, Error> {
    let records = masters::registry(settings).await?;
    let mut choices = Vec::new();
    for record in &records {
        let local = record
            .endpoints
            .first()
            .is_some_and(|endpoint| is_loopback(endpoint));
        let local_down = local && {
            let dir = data_dir.to_path_buf();
            // An unreadable status is not "down": connecting reports the real problem.
            blocking(move || {
                Ok(matches!(
                    process_base::local_master_status(&dir),
                    Ok(process_base::LocalMasterStatus::Stopped)
                ))
            })
            .await?
        };
        choices.push(MasterChoice {
            key: record.master_id().to_string(),
            label: record.label.clone(),
            local,
            local_down,
        });
    }
    Ok(choices)
}

async fn launch(
    settings: &Settings,
    kind: Kind,
    data_dir: Option<PathBuf>,
    session: Option<SessionId>,
) -> Result<Exit, Error> {
    if settings.json() || !interactive() {
        return Err(cli_err!(
            Usage,
            "setup needs an interactive terminal; for scripts use `tau setup --non-interactive` (see `tau setup --help`), `tau profiles add`, `tau projects add`, `tau sessions new` or `tau invites create`"
        ));
    }
    let data_dir = local_data_dir(data_dir)?;
    let masters = master_choices(settings, &data_dir).await?;
    if kind != Kind::FirstRun && masters.is_empty() {
        return Err(cli_err!(
            Usage,
            "no Tau server is set up yet; run `tau setup` first"
        ));
    }
    let shared = Arc::new(Shared::default());
    let device_default = default_device_name();
    let inputs = Inputs {
        kind,
        masters: masters.clone(),
        wanted: settings.master().map(str::to_owned),
        device_default: device_default.clone(),
        shared: Arc::clone(&shared),
    };
    let mut wizard = flow::build(&inputs);
    let ops = ClientOps::new(settings.clone(), data_dir);
    let mut host = SetupHost::new(ops, kind, masters, shared, device_default);
    host.preselect_session(session.map(|id| id.to_string()));
    let outcome = run_on_terminal(&mut wizard, &mut host).await;
    host.ops.shutdown().await;
    match outcome? {
        Outcome::Completed => {
            if let Some(link) = host.invite_link() {
                output::line(link)?;
            }
            Ok(Exit::Success)
        }
        _ => Err(cli_err!(
            Interrupted,
            format!("setup cancelled. {}", host.note())
        )),
    }
}

async fn scripted(settings: &Settings, args: SetupArgs) -> Result<Exit, Error> {
    let data_dir = local_data_dir(args.data_dir.clone())?;
    let mut link = None;
    if args.master_link_stdin {
        link = Some(read_stdin_line("Connection link: ").await?);
    }
    let key = if args.api_key_stdin {
        Some(read_stdin_line("API key: ").await?)
    } else {
        None
    };
    let masters = master_choices(settings, &data_dir).await?;
    let request = headless::Request {
        wanted_master: settings.master().map(str::to_owned),
        local_master: args.local_master,
        link,
        device_name: args.device_name,
        provider: args.provider,
        model: args.model,
        base_url: args.base_url,
        profile_name: args.profile_name,
        key,
        no_key: args.no_api_key,
        reasoning: args.reasoning,
        fallbacks: args.fallbacks,
        project_path: args.project_path,
        project_name: args.project_name,
        branch: args.branch,
        session_title: args.session_title,
        mode: args.mode,
    };
    let mut ops = ClientOps::new(settings.clone(), data_dir);
    let result = headless::run_with(&mut ops, request, &masters).await;
    ops.shutdown().await;
    let report = result?;
    if settings.json() {
        output::json_line(&report.json())?;
    } else {
        for line in report.lines() {
            output::line(&line)?;
        }
    }
    Ok(Exit::Success)
}

async fn read_stdin_line(prompt: &'static str) -> Result<Zeroizing<String>, Error> {
    blocking(move || {
        let secret = read_secret(prompt)?;
        Ok(Zeroizing::new(secret.as_str()?.trim().to_owned()))
    })
    .await
}
