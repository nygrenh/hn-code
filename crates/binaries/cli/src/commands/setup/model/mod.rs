//! Profile setup through the master's catalogue and profile mutation APIs.
use crate::prelude::*;

use client_state::view::{Intent, Mutation, ProfileParams, ProviderView, SecretBytes};

use crate::args::{ModelsLs, ProviderArg};
use crate::client::Client;
use crate::config::Settings;
use crate::output;

use super::prompt::{
    self,
    InputVisibility::{Secret, Visible},
};

mod reasoning;

pub(in crate::commands) async fn profile(settings: &Settings) -> Result<Exit, Error> {
    let mut prompts = prompt::Session::new(settings.json())?;
    profile_with(settings, &mut prompts).await
}

pub(super) async fn profile_with(
    settings: &Settings,
    prompts: &mut prompt::Session,
) -> Result<Exit, Error> {
    output::line("Add a model profile (Esc or Ctrl-C cancels before saving).")?;
    let choice = prompts
        .read("Provider: 1. OpenAI  2. OpenRouter [1/2]: ", Visible)
        .await?;
    let (provider_arg, provider) = match choice.trim() {
        "1" => (ProviderArg::OpenAi, ProviderView::OpenAi),
        "2" => (
            ProviderArg::OpenRouter,
            ProviderView::OpenRouter(Box::default()),
        ),
        _ => return Err(cli_err!(Usage, "choose 1 or 2")),
    };
    let name = prompts.read("Profile name: ", Visible).await?;
    if name.trim().is_empty() {
        return Err(cli_err!(Usage, "profile name cannot be empty"));
    }
    let base = prompts
        .read("Base URL (Enter for provider default): ", Visible)
        .await?;
    let browse = if provider_arg == ProviderArg::OpenRouter {
        prompts
            .read("Browse the master's model catalogue? [y/N]: ", Visible)
            .await?
            .trim()
            .eq_ignore_ascii_case("y")
    } else {
        output::line(
            "Enter an OpenAI-compatible model id manually; this provider has no model catalogue.",
        )?;
        false
    };
    if browse {
        let query = prompts
            .read("Search models (Enter for all): ", Visible)
            .await?;
        let args = ModelsLs {
            provider: provider_arg,
            query: (!query.trim().is_empty()).then(|| query.trim().to_owned()),
            tools: false,
            reasoning: false,
            refresh: false,
            limit: 50,
        };
        if let Err(error) =
            super::super::models::list(settings, settings.master(), args, false).await
        {
            output::line(&format!(
                "Catalogue unavailable: {error}. Enter a model id manually."
            ))?;
        }
    }
    let model = prompts.read("Model id: ", Visible).await?;
    if model.trim().is_empty() {
        return Err(cli_err!(Usage, "model id cannot be empty"));
    }
    let (reasoning, reasoning_label) = reasoning::read(prompts, provider_arg).await?;
    let authentication = prompts
        .read("Authentication: 1. API key  2. No key [1/2]: ", Visible)
        .await?;
    let secret = match authentication.trim() {
        "1" => {
            let key = prompts.read("API key (hidden): ", Secret).await?;
            if key.is_empty() {
                return Err(cli_err!(Usage, "API key cannot be empty"));
            }
            Some(SecretBytes::new(key.as_bytes().to_vec()))
        }
        "2" => None,
        _ => return Err(cli_err!(Usage, "choose 1 or 2")),
    };
    output::line(&format!(
        "Profile: {}\nProvider: {}\nModel: {}\nReasoning: {reasoning_label}\nBase URL: {}\nAPI key: {}",
        name.trim(),
        if provider_arg == ProviderArg::OpenAi {
            "OpenAI"
        } else {
            "OpenRouter"
        },
        model.trim(),
        if base.trim().is_empty() {
            "provider default"
        } else {
            base.trim()
        },
        if secret.is_some() {
            "set (hidden)"
        } else {
            "none"
        }
    ))?;
    let save = prompts.read("Save profile? [y/N]: ", Visible).await?;
    if !save.trim().eq_ignore_ascii_case("y") {
        output::line("Profile was not saved.")?;
        return Ok(Exit::Success);
    }
    let mut client = Client::start(settings).await?;
    let result = async {
        let master = client.select_master(settings.master())?;
        tokio::select! {
            result = async {
                client.ready(master).await?;
                client.request(Intent::Mutate(Mutation::AddProfile {
                    master, name: name.trim().to_owned(), provider, model: model.trim().to_owned(),
                    base_url: (!base.trim().is_empty()).then(|| base.trim().to_owned()),
                    params: ProfileParams { reasoning, ..ProfileParams::default() }, secret,
                })).await
            } => result,
            () = super::super::interrupted() => Err(cli_err!(Interrupted, "profile setup interrupted; a submitted profile may still be saved")),
        }
    }.await;
    client.shutdown().await;
    super::super::profiles::print_profile(result?, false)
}
