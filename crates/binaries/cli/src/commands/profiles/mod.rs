//! `hn-code profiles add|update|ls`.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::view::{
    BaseUrlChange, Intent, IntentReply, Mutation, OpenRouterView, ProfileParams, ProfileView,
    ProviderView, ReadRequest, SecretBytes,
};
use serde_json::json;

use super::catalog::ask;
use super::{connect, unexpected};
use crate::args::{ProfilesAdd, ProfilesUpdate};
use crate::client::{Client, blocking};
use crate::config::Settings;
use crate::output;
use crate::secret::read_secret;

mod settings;

/// Adds a profile. Flags are checked first, then the API key is read from
/// stdin, then the master is contacted.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for conflicting flags or an empty key; connection
/// and request failures.
pub(crate) async fn add_profile(
    settings: &Settings,
    wanted: Option<&str>,
    args: ProfilesAdd,
    json: bool,
) -> Result<Exit, Error> {
    let provider = settings::provider(args.provider, args.routing)?;
    let params = settings::params(ProfileParams::default(), &args.params);
    let secret = if args.no_secret {
        None
    } else {
        let input = blocking(|| read_secret("API key: ")).await?;
        if input.is_empty() {
            return Err(cli_err!(
                Usage,
                "empty API key; pass --no-secret to store none"
            ));
        }
        Some(SecretBytes::new(input.take()))
    };
    let reply = ask(settings, wanted, |master| {
        Intent::Mutate(Mutation::AddProfile {
            master,
            name: args.name,
            provider,
            model: args.model,
            base_url: args.base_url,
            params,
            secret,
        })
    })
    .await?;
    print_profile(reply, json)
}

/// Edits a profile against its current revision: flags left out keep their
/// value. The profile is read first, on the same connection.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for an unknown profile, nothing to change or
/// conflicting flags; [`ErrorKind::Conflict`] when the profile changed in
/// between; connection and request failures.
pub(crate) async fn update_profile(
    settings: &Settings,
    wanted: Option<&str>,
    args: ProfilesUpdate,
    json: bool,
) -> Result<Exit, Error> {
    let set_key = args.set_key;
    if !set_key && !args.changes_fields() {
        return Err(cli_err!(Usage, "nothing to change"));
    }
    let secret = if set_key {
        let input = blocking(|| read_secret("New API key: ")).await?;
        if input.is_empty() {
            return Err(cli_err!(Usage, "empty API key"));
        }
        Some(SecretBytes::new(input.take()))
    } else {
        None
    };
    let (mut client, master) = connect(settings, wanted).await?;
    let result = update_on(&mut client, master, args, secret).await;
    client.shutdown().await;
    let reply = result?;
    if set_key
        && !json
        && let IntentReply::Profile(profile, _) = &reply
    {
        output::line(&format!("replaced the API key of profile {}", profile.name))?;
    }
    print_profile(reply, json)
}

async fn update_on(
    client: &mut Client,
    master: MasterId,
    args: ProfilesUpdate,
    secret: Option<SecretBytes>,
) -> Result<IntentReply, Error> {
    let current = find_profile(client, master, &args.profile).await?;
    let profile = *current.id.id();
    let mut reply = None;
    if args.changes_fields() {
        let update = update_of(&current, args)?;
        reply = Some(client.request(Intent::Mutate(update)).await?);
    }
    if let Some(secret) = secret {
        let set = Mutation::SetProfileSecret {
            master,
            profile,
            secret,
        };
        reply = Some(client.request(Intent::Mutate(set)).await?);
    }
    reply.ok_or_else(|| cli_err!(Usage, "nothing to change"))
}

/// The change `args` makes to `current`.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for nothing to change, routing flags on a profile
/// that is not OpenRouter, and as [`settings::routing`].
pub(crate) fn update_of(current: &ProfileView, args: ProfilesUpdate) -> Result<Mutation, Error> {
    let routing = args.clear_routing || args.routing.any();
    let openrouter = match (&current.provider, routing) {
        (_, false) => None,
        (ProviderView::OpenRouter(settings), true) => {
            let base = if args.clear_routing {
                OpenRouterView::default()
            } else {
                (**settings).clone()
            };
            Some(Box::new(settings::routing(base, args.routing)?))
        }
        (_, true) => return Err(settings::routing_needs_openrouter()),
    };
    let params = args
        .params
        .any()
        .then(|| settings::params(current.params, &args.params));
    let base_url = match (args.base_url, args.clear_base_url) {
        (Some(url), _) => BaseUrlChange::Set(url),
        (None, true) => BaseUrlChange::Clear,
        (None, false) => BaseUrlChange::Keep,
    };
    if args.name.is_none()
        && args.model.is_none()
        && base_url == BaseUrlChange::Keep
        && params.is_none()
        && openrouter.is_none()
    {
        return Err(cli_err!(Usage, "nothing to change"));
    }
    Ok(Mutation::UpdateProfile {
        master: current.id.master(),
        profile: *current.id.id(),
        expected_revision: current.revision,
        name: args.name,
        model: args.model,
        base_url,
        params,
        openrouter,
    })
}

async fn find_profile(
    client: &mut Client,
    master: MasterId,
    wanted: &str,
) -> Result<ProfileView, Error> {
    let read = Intent::Read(ReadRequest::ListProfiles(master));
    let IntentReply::Profiles { profiles, .. } = client.request(read).await? else {
        return Err(unexpected());
    };
    resolve_profile(profiles, wanted)
}

pub(super) fn print_profile(reply: IntentReply, json: bool) -> Result<Exit, Error> {
    let IntentReply::Profile(profile, replayed) = reply else {
        return Err(unexpected());
    };
    if json {
        output::json_line(
            &json!({ "profile": output::profile(&profile), "replayed": output::replayed(replayed) }),
        )?;
    } else {
        output::line(&output::profile_text(&profile))?;
    }
    Ok(Exit::Success)
}

/// # Errors
///
/// Connection and request failures.
pub(crate) async fn list_profiles(
    settings: &Settings,
    wanted: Option<&str>,
    json: bool,
) -> Result<Exit, Error> {
    let reply = ask(settings, wanted, |master| {
        Intent::Read(ReadRequest::ListProfiles(master))
    })
    .await?;
    let IntentReply::Profiles {
        profiles,
        title_profile,
    } = reply
    else {
        return Err(unexpected());
    };
    if json {
        let list: Vec<_> = profiles.iter().map(output::profile).collect();
        output::json_line(&json!({
            "profiles": list,
            "title_profile": title_profile.map(|profile| profile.to_string()),
        }))?;
    } else {
        let rows: Vec<_> = profiles.iter().map(output::profile_text).collect();
        output::lines_or_note(
            &rows,
            "No profiles yet. Create one with `hn-code setup` or `hn-code profiles add`.",
        )?;
    }
    Ok(Exit::Success)
}

/// The profile whose name or id is `wanted`.
///
/// # Errors
///
/// [`ErrorKind::Usage`] when none or several match.
pub(crate) fn resolve_profile(
    profiles: Vec<ProfileView>,
    wanted: &str,
) -> Result<ProfileView, Error> {
    let mut found: Vec<ProfileView> = profiles
        .into_iter()
        .filter(|view| view.name == wanted || view.id.id().to_string() == wanted)
        .collect();
    match found.len() {
        1 => found
            .pop()
            .ok_or_else(|| cli_err!(Usage, "no such profile")),
        0 => Err(cli_err!(
            Usage,
            format!("no profile named {wanted}; list them with `hn-code profiles ls`")
        )),
        _ => Err(cli_err!(
            Usage,
            format!("several profiles are named {wanted}; use the profile id")
        )),
    }
}
