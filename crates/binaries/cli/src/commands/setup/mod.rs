//! First-launch and explicit setup; persistence is owned by the existing pairing and profile flows.
use crate::prelude::*;

use std::path::PathBuf;

use crate::args::MastersAdd;
use crate::client::blocking;
use crate::config::Settings;
use crate::{invite, output};

pub(super) use model::profile;
use prompt::InputVisibility::{Secret, Visible};
pub(super) use prompt::interactive;

mod choices;
mod device;
mod guided;
mod model;
mod policy;
mod prompt;

pub(super) async fn master(settings: &Settings, data_dir: Option<PathBuf>) -> Result<Exit, Error> {
    let mut prompts = prompt::Session::new(settings.json())?;
    output::line("Set up Tau (Esc or Ctrl-C cancels).")?;
    output::line("1. Start a local master in the background\n2. Connect to an existing master")?;
    let choice = prompts.read("Choice [1/2]: ", Visible).await?;
    if !matches!(choice.trim(), "1" | "2") {
        return Err(cli_err!(Usage, "choose 1 or 2"));
    }
    let label = prompts
        .read("Master label (Enter for default): ", Visible)
        .await?;
    let parts = match choice.trim() {
        "1" => {
            let data_dir = data_dir
                .filter(|path| !path.as_os_str().is_empty())
                .unwrap_or_else(|| settings.dir().join("master"));
            let timeout = settings.timeout();
            let uri = blocking(move || {
                process_base::start_background_master(&data_dir, timeout)
                    .map_err(|error| cli_err!(Runtime, "local master could not start", error))
            })
            .await?;
            let uri = zeroize::Zeroizing::new(uri);
            invite::from_uri(&uri)?
        }
        "2" => {
            output::line(
                "On a connected device run `tau invites create` to get a single-use connection URL.",
            )?;
            let uri = prompts.read("Invite URI (hidden): ", Secret).await?;
            invite::from_uri(&uri)?
        }
        _ => return Err(cli_err!(Usage, "choose 1 or 2")),
    };
    let master_id = parts.master().to_string();
    let args = MastersAdd {
        label: (!label.trim().is_empty()).then(|| label.trim().to_owned()),
        device_name: None,
        master_key: None,
        endpoint: Vec::new(),
        invite_id: None,
    };
    // Pairing drains the client and stores credentials only after the master accepts.
    super::masters::add_parts(settings, args, parts, false).await?;
    output::line(
        "Master connected. Add a model with `tau profiles setup`; create a connection URL with `tau invites create`.",
    )?;
    let models = prompts
        .read("Set up a model profile now? [y/N]: ", Visible)
        .await?;
    if models.trim().eq_ignore_ascii_case("y") {
        model::profile_with(
            &settings.clone().with_master(Some(master_id.clone())),
            &mut prompts,
        )
        .await?;
    }
    let focused = settings.clone().with_master(Some(master_id));
    if choices::confirm(
        &mut prompts,
        "Register a project and create your first session now? [y/N]: ",
    )
    .await?
    {
        wizard_with(&focused, Wizard::Project, &mut prompts).await?;
    }
    Ok(Exit::Success)
}

/// Every guided flow owns one client and drains it on success, error and interruption.
pub(super) enum Wizard {
    Project,
    Session,
    Invite,
    Policy(Option<client_state::re_exports::SessionId>),
}

pub(super) async fn wizard(settings: &Settings, wizard: Wizard) -> Result<Exit, Error> {
    let mut prompts = prompt::Session::new(settings.json())?;
    wizard_with(settings, wizard, &mut prompts).await
}

async fn wizard_with(
    settings: &Settings,
    wizard: Wizard,
    prompts: &mut prompt::Session,
) -> Result<Exit, Error> {
    let focused = choices::master(settings, prompts).await?;
    let mut client = crate::client::Client::start(&focused).await?;
    let result = tokio::select! {
        result = async {
            let master = client.select_master(focused.master())?;
            client.ready(master).await?;
            match wizard {
                Wizard::Project => guided::project(&mut client, master, prompts).await,
                Wizard::Session => guided::session(&mut client, master, prompts, None, None).await,
                Wizard::Invite => device::invite(&mut client, master, prompts).await,
                Wizard::Policy(session) => policy::run(&mut client, master, prompts, session).await,
            }
        } => result,
        () = super::interrupted() => Err(cli_err!(Interrupted, "setup interrupted; submitted changes may still complete")),
    };
    client.shutdown().await;
    result
}
