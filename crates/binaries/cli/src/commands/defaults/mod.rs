//! `hn-code defaults show|set`: what new sessions start with, saved on the master.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::re_exports::ProfileId;
use client_state::view::{
    Intent, IntentReply, Mode, Permission, ProfileView, ReadRequest, SessionDefaults,
};
use serde_json::json;

use super::connect;
use super::profiles::resolve_profile;
use super::unexpected;
use crate::args::DefaultsSet;
use crate::client::Client;
use crate::config::Settings;
use crate::output;

/// Shows the saved defaults.
///
/// # Errors
///
/// Connection and request failures.
pub(crate) async fn show(
    settings: &Settings,
    wanted: Option<&str>,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let result = read(&mut client, master).await;
    let profiles = list_profiles(&mut client, master).await;
    client.shutdown().await;
    print(&result?, &profiles.unwrap_or_default(), json)
}

/// Changes the saved defaults: reads them, applies the flags, and replaces them whole.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for no flag, or an unknown or ambiguous profile; connection and
/// request failures. Nothing is saved on error.
pub(crate) async fn set(
    settings: &Settings,
    wanted: Option<&str>,
    args: DefaultsSet,
    json: bool,
) -> Result<Exit, Error> {
    if !args.changes_anything() {
        return Err(cli_err!(Usage, "nothing to change"));
    }
    let (mut client, master) = connect(settings, wanted).await?;
    let result = replace(&mut client, master, args).await;
    let profiles = list_profiles(&mut client, master).await;
    client.shutdown().await;
    print(&result?, &profiles.unwrap_or_default(), json)
}

async fn read(client: &mut Client, master: MasterId) -> Result<SessionDefaults, Error> {
    let read = Intent::Read(ReadRequest::GetSessionDefaults(master));
    match client.request(read).await? {
        IntentReply::SessionDefaults(defaults) => Ok(defaults),
        _ => Err(unexpected()),
    }
}

async fn list_profiles(client: &mut Client, master: MasterId) -> Result<Vec<ProfileView>, Error> {
    let read = Intent::Read(ReadRequest::ListProfiles(master));
    match client.request(read).await? {
        IntentReply::Profiles { profiles, .. } => Ok(profiles),
        _ => Err(unexpected()),
    }
}

async fn replace(
    client: &mut Client,
    master: MasterId,
    args: DefaultsSet,
) -> Result<SessionDefaults, Error> {
    let profile = match &args.profile {
        Some(wanted) => {
            let profiles = list_profiles(client, master).await?;
            Some(*resolve_profile(profiles, wanted)?.id.id())
        }
        None => None,
    };
    let current = read(client, master).await?;
    let defaults = patched(current, &args, profile);
    let set = Intent::SetSessionDefaults { master, defaults };
    match client.request(set).await? {
        IntentReply::SessionDefaults(saved) => Ok(saved),
        _ => Err(unexpected()),
    }
}

/// `current` with the flags in `args` applied; `profile` is the resolved `--profile`.
pub(crate) fn patched(
    current: SessionDefaults,
    args: &DefaultsSet,
    profile: Option<ProfileId>,
) -> SessionDefaults {
    SessionDefaults {
        mode: args.mode.map_or(current.mode, Mode::from),
        default_profile: if args.clear_profile {
            None
        } else {
            profile.or(current.default_profile)
        },
        edit: args.edit.map_or(current.edit, Permission::from),
        run_commands: args.commands.map_or(current.run_commands, Permission::from),
    }
}

fn print(defaults: &SessionDefaults, profiles: &[ProfileView], json: bool) -> Result<Exit, Error> {
    let profile_name = defaults.default_profile.map(|id| {
        profiles
            .iter()
            .find(|profile| *profile.id.id() == id)
            .map_or_else(|| id.to_string(), |profile| profile.name.clone())
    });
    if json {
        output::json_line(&json!({
            "mode": defaults.mode.wire_name(),
            "default_profile": defaults.default_profile.map(|id| id.to_string()),
            "default_profile_name": profile_name,
            "reads": "allow",
            "edit": defaults.edit.wire_name(),
            "run_commands": defaults.run_commands.wire_name(),
            "commands_sandboxed": false,
        }))?;
        return Ok(Exit::Success);
    }
    output::line("New sessions start with:")?;
    for wording in client_present::defaults_summary(defaults) {
        output::line(&format!(
            "  {}",
            wording.headline(client_present::Case::Sentence)
        ))?;
        if let Some(detail) = &wording.detail {
            output::line(&format!("    {detail}"))?;
        }
    }
    output::line(&format!(
        "  Model: {}",
        profile_name.as_deref().unwrap_or("none; chosen per turn")
    ))?;
    let scope = client_present::defaults_scope();
    output::line(&scope.headline(client_present::Case::Sentence))?;
    if let Some(detail) = &scope.detail {
        output::line(detail)?;
    }
    Ok(Exit::Success)
}
