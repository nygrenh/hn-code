//! Profile requests to domain commands. The protocol checks shapes only; unknown codes
//! and domain bounds are rejected here as `invalid_request` naming the wire field.
use crate::prelude::*;

use catalog::{
    BaseUrl, ContextWindow, FirstTokenSecs, ModelName, ModelServerSettings, ProfileName,
    ProfileParams, ProviderKind, ProviderSettings, QueueOrder, ReasoningBudgetTokens,
    ReasoningConfig, ReasoningEffort, ReasoningVisibility, RequestsAtOnce, SetModelServer,
    WindowSource,
};
use master_runtime::{AddProfile, UpdateProfile};
use protocol::{
    BaseUrlChoice, ContextWindowW, ProviderKindCode, QueueOrderCode, ReasoningLevel,
    ReasoningModeCode, ReasoningVisibilityCode, WindowSourceCode, WireError,
};

use super::{check, revision};
use crate::wire::errors::malformed_request;

mod openrouter;

/// The domain kind of a wire provider kind code.
pub(crate) fn provider_kind(code: ProviderKindCode) -> Result<ProviderKind, WireError> {
    match code {
        ProviderKindCode::OPENAI => Ok(ProviderKind::OpenAi),
        ProviderKindCode::OPENROUTER => Ok(ProviderKind::OpenRouter),
        _ => Err(malformed_request("provider_kind")),
    }
}

pub(crate) fn add_profile(body: protocol::AddProfile) -> Result<AddProfile, WireError> {
    let secret = body.secret.as_ref().map(provider_secret).transpose()?;
    let provider = match (provider_kind(body.provider_kind)?, body.openrouter) {
        (ProviderKind::OpenAi, None) => ProviderSettings::OpenAi,
        (ProviderKind::OpenRouter, Some(settings)) => {
            ProviderSettings::OpenRouter(openrouter::settings(&settings)?)
        }
        (ProviderKind::OpenAi, Some(_)) | (ProviderKind::OpenRouter, None) => {
            return Err(malformed_request("openrouter"));
        }
    };
    Ok(AddProfile {
        name: check("name", ProfileName::try_from(body.name.as_str()))?,
        provider,
        model: check("model", ModelName::try_from(body.model.as_str()))?,
        base_url: body
            .base_url
            .as_deref()
            .map(|url| check("base_url", BaseUrl::try_from(url)))
            .transpose()?,
        params: profile_params(body.params)?,
        secret,
    })
}

pub(crate) fn set_model_server(
    body: protocol::SetModelServer,
) -> Result<SetModelServer, WireError> {
    let settings = body.server.settings;
    Ok(SetModelServer {
        address: body.server.address,
        settings: ModelServerSettings {
            requests_at_once: settings
                .requests_at_once
                .map(|requests| check("requests_at_once", RequestsAtOnce::try_from(requests)))
                .transpose()?,
            order: match settings.order {
                QueueOrderCode::TO_END => QueueOrder::ToEnd,
                QueueOrderCode::TAKE_TURNS => QueueOrder::TakeTurns,
                _ => return Err(malformed_request("order")),
            },
            first_token: check(
                "first_token_secs",
                FirstTokenSecs::try_from(settings.first_token_secs),
            )?,
        },
    })
}

/// An update; OpenRouter settings replace the old ones whole, and the runtime rejects
/// them for a profile of another kind.
pub(crate) fn update_profile(body: &protocol::UpdateProfile) -> Result<UpdateProfile, WireError> {
    Ok(UpdateProfile {
        profile_id: body.profile_id,
        expected_revision: revision(body.expected_revision)?,
        name: body
            .name
            .as_deref()
            .map(|name| check("name", ProfileName::try_from(name)))
            .transpose()?,
        model: body
            .model
            .as_deref()
            .map(|model| check("model", ModelName::try_from(model)))
            .transpose()?,
        base_url: match &body.base_url {
            BaseUrlChoice::Keep => None,
            BaseUrlChoice::Set(url) => {
                Some(Some(check("base_url", BaseUrl::try_from(url.as_str()))?))
            }
            BaseUrlChoice::Clear => Some(None),
        },
        params: body.params.map(profile_params).transpose()?,
        provider: body
            .openrouter
            .as_ref()
            .map(|settings| openrouter::settings(settings).map(ProviderSettings::OpenRouter))
            .transpose()?,
    })
}

fn profile_params(params: protocol::ProfileParamsW) -> Result<ProfileParams, WireError> {
    Ok(ProfileParams {
        max_output_tokens: params
            .max_output_tokens
            .map(|tokens| check("params.max_output_tokens", tokens.try_into()))
            .transpose()?,
        context_window: params.context_window.map(context_window).transpose()?,
        temperature_milli: params
            .temperature_milli
            .map(|milli| check("params.temperature_milli", milli.try_into()))
            .transpose()?,
        reasoning: reasoning(params.reasoning)?,
        reasoning_visibility: match params.reasoning.visibility {
            ReasoningVisibilityCode::SHOWN => ReasoningVisibility::Shown,
            ReasoningVisibilityCode::HIDDEN => ReasoningVisibility::Hidden,
            _ => return Err(malformed_request("params.reasoning.visibility")),
        },
    })
}

fn context_window(window: ContextWindowW) -> Result<ContextWindow, WireError> {
    Ok(ContextWindow {
        tokens: check("params.context_window.tokens", window.tokens.try_into())?,
        source: match window.source {
            WindowSourceCode::USER => WindowSource::User,
            WindowSourceCode::CATALOGUE => WindowSource::Catalogue,
            WindowSourceCode::SERVER => WindowSource::Server,
            _ => return Err(malformed_request("params.context_window.source")),
        },
    })
}

fn reasoning(wire: protocol::ReasoningW) -> Result<ReasoningConfig, WireError> {
    let config = match (wire.mode, wire.effort, wire.budget_tokens) {
        (ReasoningModeCode::DEFAULT, None, None) => ReasoningConfig::Default,
        (ReasoningModeCode::OFF, None, None) => ReasoningConfig::Off,
        (ReasoningModeCode::EFFORT, Some(level), None) => {
            ReasoningConfig::Effort(reasoning_effort(level)?)
        }
        (ReasoningModeCode::BUDGET, None, Some(tokens)) => ReasoningConfig::Budget(check(
            "params.reasoning.budget_tokens",
            ReasoningBudgetTokens::try_from(tokens),
        )?),
        _ => return Err(malformed_request("params.reasoning.mode")),
    };
    Ok(config)
}

fn reasoning_effort(level: ReasoningLevel) -> Result<ReasoningEffort, WireError> {
    match level {
        ReasoningLevel::MINIMAL => Ok(ReasoningEffort::Minimal),
        ReasoningLevel::LOW => Ok(ReasoningEffort::Low),
        ReasoningLevel::MEDIUM => Ok(ReasoningEffort::Medium),
        ReasoningLevel::HIGH => Ok(ReasoningEffort::High),
        ReasoningLevel::XHIGH => Ok(ReasoningEffort::XHigh),
        ReasoningLevel::MAX => Ok(ReasoningEffort::Max),
        _ => Err(malformed_request("params.reasoning.effort")),
    }
}

pub(crate) fn provider_secret(
    secret: &protocol::WriteOnlySecret,
) -> Result<key_store::WriteOnlySecret, WireError> {
    check(
        "secret",
        key_store::WriteOnlySecret::new(secret.expose().to_vec()),
    )
}

pub(crate) fn probe_local_models(
    body: &protocol::ProbeLocalModels,
) -> Result<(BaseUrl, Option<&str>), WireError> {
    let url = check("base_url", BaseUrl::try_from(body.base_url.as_str()))?;
    let key = body
        .secret
        .as_ref()
        .map(|secret| check("secret", std::str::from_utf8(secret.expose())))
        .transpose()?;
    Ok((url, key))
}
