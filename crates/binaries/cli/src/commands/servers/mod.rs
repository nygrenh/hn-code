//! `hn-code servers ls|set`: how many requests each model server gets and who goes next.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::view::{
    Intent, IntentReply, ModelServerSettings, ModelServerView, ProfileView, QueueOrder, ReadRequest,
};
use serde_json::{Value, json};

use super::{connect, unexpected};
use crate::args::ServersSet;
use crate::client::Client;
use crate::config::Settings;
use crate::output;

/// Lists the model servers that profiles use, by address.
///
/// # Errors
///
/// Connection and request failures.
pub(crate) async fn list(
    settings: &Settings,
    wanted: Option<&str>,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let result = read(&mut client, master).await;
    client.shutdown().await;
    let (servers, profiles) = result?;
    for server in &servers {
        print(server, &profiles, json)?;
    }
    if servers.is_empty() && !json {
        output::line("no model servers; add a profile first")?;
    }
    Ok(Exit::Success)
}

/// Changes a server: reads its settings, applies the flags, and replaces them whole.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for no flag or a server that no profile uses; connection and
/// request failures. Nothing is saved on error.
pub(crate) async fn set(
    settings: &Settings,
    wanted: Option<&str>,
    args: ServersSet,
    json: bool,
) -> Result<Exit, Error> {
    if !args.changes_anything() {
        return Err(cli_err!(Usage, "nothing to change"));
    }
    let (mut client, master) = connect(settings, wanted).await?;
    let result = replace(&mut client, master, &args).await;
    client.shutdown().await;
    let (server, profiles) = result?;
    print(&server, &profiles, json)?;
    Ok(Exit::Success)
}

async fn read(
    client: &mut Client,
    master: MasterId,
) -> Result<(Vec<ModelServerView>, Vec<ProfileView>), Error> {
    let read = Intent::Read(ReadRequest::ListProfiles(master));
    match client.request(read).await? {
        IntentReply::Profiles {
            servers, profiles, ..
        } => Ok((servers, profiles)),
        _ => Err(unexpected()),
    }
}

async fn replace(
    client: &mut Client,
    master: MasterId,
    args: &ServersSet,
) -> Result<(ModelServerView, Vec<ProfileView>), Error> {
    let (servers, profiles) = read(client, master).await?;
    let Some(mut server) = servers
        .into_iter()
        .find(|server| server.address == args.server)
    else {
        return Err(cli_err!(
            Usage,
            "no model profile uses this server; see `hn-code servers ls`"
        ));
    };
    server.settings = patched(server.settings, args);
    let set = Intent::SetModelServer { master, server };
    match client.request(set).await? {
        IntentReply::ModelServer(saved) => Ok((saved, profiles)),
        _ => Err(unexpected()),
    }
}

/// `current` with the flags in `args` applied.
fn patched(current: ModelServerSettings, args: &ServersSet) -> ModelServerSettings {
    ModelServerSettings {
        requests_at_once: match args.requests_at_once {
            _ if args.no_limit => None,
            Some(requests) => Some(requests.get()),
            None => current.requests_at_once,
        },
        order: args.order.map_or(current.order, QueueOrder::from),
        first_token_secs: args
            .first_token
            .map_or(current.first_token_secs, |secs| secs.get()),
    }
}

fn print(server: &ModelServerView, profiles: &[ProfileView], json: bool) -> Result<(), Error> {
    let users: Vec<_> = profiles
        .iter()
        .filter(|profile| profile.server == server.address)
        .map(|profile| profile.name.as_str())
        .collect();
    if json {
        return output::json_line(&record(server, &users));
    }
    output::line(&format!(
        "{}\n  {}\n  used by {}",
        server.address,
        client_present::model_server_settings(&server.settings),
        users.join(", ")
    ))
}

fn record(server: &ModelServerView, users: &[&str]) -> Value {
    json!({
        "server": server.address.as_str(),
        "requests_at_once": server.settings.requests_at_once,
        "order": server.settings.order.wire_name(),
        "first_token_secs": server.settings.first_token_secs,
        "profiles": users,
    })
}
