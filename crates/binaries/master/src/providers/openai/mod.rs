//! OpenAI-compatible profiles as `hn-code-agent-openai` settings.
use crate::prelude::*;

use agent_openai::{OpenAiConfig, ReasoningEffort};
use catalog::{ModelProfile, ReasoningConfig, ReasoningEffort as ProfileEffort};

/// Maps an OpenAI-compatible profile and its key to adapter settings.
///
/// # Errors
///
/// `Config` when the adapter refuses a value or the profile asks for reasoning the
/// adapter lacks; the profile is then unusable.
pub(crate) fn openai_config(
    profile: &ModelProfile,
    key: Option<&str>,
) -> Result<OpenAiConfig, Error> {
    let parts = profile.parts();
    let base_url = parts.base_url.as_ref().map(|url| url.as_str().to_owned());
    let mut config = match (key, base_url) {
        (None, Some(url)) => OpenAiConfig::try_new_without_api_key(parts.model.as_str(), url),
        // Keep the existing hosted-profile behavior when no key was stored.
        (key, url) => {
            OpenAiConfig::try_new_with_base_url(key.unwrap_or("unused"), parts.model.as_str(), url)
        }
    }
    .map_err(refused)?;
    let params = parts.params;
    if let Some(tokens) = params.max_output_tokens {
        config = config.with_max_tokens(tokens.get()).map_err(refused)?;
    }
    if let Some(milli) = params.temperature_milli {
        config = config
            .with_temperature(f32::from(milli.get()) / 1000.0)
            .map_err(refused)?;
    }
    let effort = match params.reasoning {
        ReasoningConfig::Default => return Ok(config),
        ReasoningConfig::Off => ReasoningEffort::None,
        ReasoningConfig::Budget(_) => {
            return Err(master_err!(
                Config,
                "openai profiles cannot set a reasoning budget"
            ));
        }
        ReasoningConfig::Effort(ProfileEffort::Minimal) => ReasoningEffort::Minimal,
        ReasoningConfig::Effort(ProfileEffort::Low) => ReasoningEffort::Low,
        ReasoningConfig::Effort(ProfileEffort::Medium) => ReasoningEffort::Medium,
        ReasoningConfig::Effort(ProfileEffort::High) => ReasoningEffort::High,
        ReasoningConfig::Effort(ProfileEffort::XHigh) => ReasoningEffort::XHigh,
        ReasoningConfig::Effort(ProfileEffort::Max) => ReasoningEffort::Max,
    };
    Ok(config.with_reasoning_effort(effort))
}

fn refused(error: agent_openai::Error) -> Error {
    master_err!(Config, "openai adapter refused the profile", error)
}
