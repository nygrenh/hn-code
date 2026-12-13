//! Guided setup: full-screen wizards on `hn-code-tui-wizard`, plus the scripted `--non-interactive` mode.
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
pub(super) use overview::missing;

mod driver;
mod facts;
mod flow;
mod headless;
mod host;
mod ops;
mod overview;

#[cfg(test)]
mod tests;

/// The wizards besides `hn-code setup` and `hn-code profiles setup`.
#[derive(Clone, Copy, Debug)]
pub(super) enum Wizard {
    Project,
    Session,
    Invite,
    Policy(Option<SessionId>),
}

/// `hn-code setup`: the guided first run, or the scripted run with `--non-interactive`.
///
/// # Errors
///
/// [`ErrorKind::Usage`] without a terminal or for flags that do not add up;
/// [`ErrorKind::Interrupted`] when the user cancels; connection and request failures.
pub(super) async fn run(settings: &Settings, args: SetupArgs) -> Result<Exit, Error> {
    if args.non_interactive {
        return scripted(settings, args).await;
    }
    if settings.json() || !interactive() {
        return launch(settings, Kind::FirstRun, args.data_dir, None, false).await;
    }
    // On a finished system show what exists and what could be added.
    match overview::menu(settings, args.data_dir.clone()).await? {
        overview::Next::Setup => launch(settings, Kind::FirstRun, args.data_dir, None, false).await,
        overview::Next::Done => Ok(Exit::Success),
        overview::Next::Wizard(kind) => launch(settings, kind, args.data_dir, None, false).await,
    }
}

/// The first run of bare `hn-code` on a machine with nothing set up.
///
/// # Errors
///
/// As [`run`].
pub(super) async fn first_run(
    settings: &Settings,
    data_dir: Option<PathBuf>,
) -> Result<Exit, Error> {
    launch(settings, Kind::FirstRun, data_dir, None, true).await
}

/// `hn-code profiles setup`.
///
/// # Errors
///
/// As [`run`].
pub(super) async fn profile(settings: &Settings) -> Result<Exit, Error> {
    launch(settings, Kind::Profile, None, None, false).await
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
    launch(settings, kind, None, session, false).await
}

/// The local master's data directory: `--data-dir`, else `HN_CODE_DATA_DIR`, else the
/// master's own default. The one place every wizard resolves it.
fn local_data_dir(explicit: Option<PathBuf>) -> Result<PathBuf, Error> {
    resolve_data_dir(
        explicit,
        std::env::var_os("HN_CODE_DATA_DIR").map(PathBuf::from),
        process_base::default_master_data_dir,
    )
}

fn resolve_data_dir(
    explicit: Option<PathBuf>,
    from_env: Option<PathBuf>,
    default: impl FnOnce() -> Result<PathBuf, process_base::Error>,
) -> Result<PathBuf, Error> {
    let chosen = [explicit, from_env]
        .into_iter()
        .flatten()
        .find(|path| !path.as_os_str().is_empty());
    match chosen {
        Some(path) => std::path::absolute(path)
            .map_err(|error| cli_err!(Config, "data directory path is invalid", error)),
        None => default().map_err(|error| {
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
    opens_chat: bool,
) -> Result<Exit, Error> {
    if settings.json() || !interactive() {
        return Err(cli_err!(
            Usage,
            "setup needs an interactive terminal; for scripts use `hn-code setup --non-interactive` (see `hn-code setup --help`), `hn-code profiles add`, `hn-code projects add`, `hn-code sessions new` or `hn-code invites create`"
        ));
    }
    let data_dir = local_data_dir(data_dir)?;
    let masters = master_choices(settings, &data_dir).await?;
    if kind != Kind::FirstRun && masters.is_empty() {
        return Err(cli_err!(
            Usage,
            "no hn-code server is set up yet; run `hn-code setup` first"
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
        repo: flow::project::current_repo(),
    };
    let mut wizard = flow::build(&inputs);
    let ops = ClientOps::new(settings.clone(), data_dir);
    let mut host = SetupHost::new(ops, kind, masters, shared, device_default);
    host.preselect_session(session.map(|id| id.to_string()));
    host.set_opens_chat(opens_chat);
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
        use_reported_context: args.use_reported_context,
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
