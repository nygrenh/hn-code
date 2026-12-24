//! The `model_profiles` row and its parameter columns.
use crate::prelude::*;

use catalog::{
    BaseUrl, ContextWindow, ContextWindowTokens, CredentialRef, MaxOutputTokens, ModelName,
    ModelProfile, ModelProfileParts, ProfileName, ProfileParams, ProviderKind, ProviderSettings,
    ReasoningBudgetTokens, ReasoningConfig, ReasoningEffort, ReasoningVisibility, Revision,
    SecretState, TemperatureMilli, WindowSource,
};
use id_base::ProfileId;

use crate::{
    columns::{actor_from, bytes_from, int_from, time_from},
    error::corrupt,
    server::address_from,
};

use super::ENTITY;

/// A `model_profiles` row with its session-usage count.
pub(super) struct ProfileRow {
    pub(super) base_url: Option<String>,
    pub(super) change_seq: i64,
    pub(super) context_window_source: Option<String>,
    pub(super) context_window_tokens: Option<i64>,
    pub(super) created_at: i64,
    pub(super) created_by_device: Option<Vec<u8>>,
    pub(super) created_by_kind: String,
    pub(super) credential_ref: Option<String>,
    pub(super) max_output_tokens: Option<i64>,
    pub(super) model: String,
    pub(super) name: String,
    pub(super) profile_id: Vec<u8>,
    pub(super) provider_kind: String,
    pub(super) reasoning_budget: Option<i64>,
    pub(super) reasoning_effort: Option<String>,
    pub(super) reasoning_hidden: i64,
    pub(super) reasoning_mode: String,
    pub(super) revision: i64,
    pub(super) secret_state: String,
    pub(super) server_address: String,
    pub(super) temperature_milli: Option<i64>,
    pub(super) updated_at: i64,
    pub(super) updated_by_device: Option<Vec<u8>>,
    pub(super) updated_by_kind: String,
    pub(super) used_by_sessions: i64,
}

/// The parameter columns of a [`ProfileParams`].
pub(super) struct ParamColumns {
    pub(super) context_window_source: Option<&'static str>,
    pub(super) context_window_tokens: Option<i64>,
    pub(super) max_output_tokens: Option<i64>,
    pub(super) reasoning_budget: Option<i64>,
    pub(super) reasoning_effort: Option<&'static str>,
    pub(super) reasoning_hidden: i64,
    pub(super) reasoning_mode: &'static str,
    pub(super) temperature_milli: Option<i64>,
}

impl From<ProfileParams> for ParamColumns {
    fn from(params: ProfileParams) -> Self {
        let (reasoning_mode, reasoning_effort, reasoning_budget) = match params.reasoning {
            ReasoningConfig::Default => ("default", None, None),
            ReasoningConfig::Off => ("off", None, None),
            ReasoningConfig::Effort(effort) => ("effort", Some(effort.as_str()), None),
            ReasoningConfig::Budget(budget) => ("budget", None, Some(i64::from(budget.get()))),
        };
        Self {
            context_window_source: params.context_window.map(|window| window.source.as_str()),
            context_window_tokens: params
                .context_window
                .map(|window| i64::from(window.tokens.get())),
            max_output_tokens: params.max_output_tokens.map(|value| i64::from(value.get())),
            reasoning_budget,
            reasoning_effort,
            reasoning_hidden: match params.reasoning_visibility {
                ReasoningVisibility::Shown => 0,
                ReasoningVisibility::Hidden => 1,
            },
            reasoning_mode,
            temperature_milli: params.temperature_milli.map(|value| i64::from(value.get())),
        }
    }
}

impl ProfileRow {
    /// Returns the stored profile id.
    pub(super) fn id(&self) -> StoreResult<ProfileId> {
        bytes_from(self.profile_id.clone(), ENTITY, "profile_id").map(ProfileId::from_bytes)
    }

    /// Returns the stored provider kind.
    pub(super) fn kind(&self) -> StoreResult<ProviderKind> {
        ProviderKind::try_from(self.provider_kind.as_str()).stored(ENTITY, "provider_kind")
    }

    /// Validates the row with its provider settings; any domain rejection is `Corrupt`.
    pub(super) fn into_profile(self, provider: ProviderSettings) -> StoreResult<ModelProfile> {
        let secret = match (self.secret_state.as_str(), self.credential_ref) {
            ("none", None) => SecretState::None,
            ("set", Some(credential)) => SecretState::Set(
                CredentialRef::try_from(credential).stored(ENTITY, "credential_ref")?,
            ),
            _ => return Err(corrupt(ENTITY, "secret_state")),
        };
        let params = ProfileParams {
            max_output_tokens: self
                .max_output_tokens
                .map(|value| {
                    let value: u32 = int_from(value, ENTITY, "max_output_tokens")?;
                    MaxOutputTokens::try_from(value).stored(ENTITY, "max_output_tokens")
                })
                .transpose()?,
            context_window: context_window_from(
                self.context_window_tokens,
                self.context_window_source.as_deref(),
            )?,
            temperature_milli: self
                .temperature_milli
                .map(|value| {
                    let value: u16 = int_from(value, ENTITY, "temperature_milli")?;
                    TemperatureMilli::try_from(value).stored(ENTITY, "temperature_milli")
                })
                .transpose()?,
            reasoning: reasoning_from(
                &self.reasoning_mode,
                self.reasoning_effort.as_deref(),
                self.reasoning_budget,
            )?,
            reasoning_visibility: match self.reasoning_hidden {
                0 => ReasoningVisibility::Shown,
                1 => ReasoningVisibility::Hidden,
                _ => return Err(corrupt(ENTITY, "reasoning_hidden")),
            },
        };
        let profile_id = ProfileId::from_bytes(bytes_from(self.profile_id, ENTITY, "profile_id")?);
        let server = address_from(&self.server_address, ENTITY, "server_address")?;
        let profile = ModelProfile::from_parts(ModelProfileParts {
            profile_id,
            name: ProfileName::try_from(self.name).stored(ENTITY, "name")?,
            provider,
            model: ModelName::try_from(self.model).stored(ENTITY, "model")?,
            base_url: self
                .base_url
                .map(|url| BaseUrl::try_from(url).stored(ENTITY, "base_url"))
                .transpose()?,
            params,
            secret,
            created_by: actor_from(
                &self.created_by_kind,
                self.created_by_device,
                ENTITY,
                "created_by",
            )?,
            created_at: time_from(self.created_at, ENTITY, "created_at")?,
            updated_by: actor_from(
                &self.updated_by_kind,
                self.updated_by_device,
                ENTITY,
                "updated_by",
            )?,
            updated_at: time_from(self.updated_at, ENTITY, "updated_at")?,
            revision: Revision::try_from(self.revision).stored(ENTITY, "revision")?,
            change_seq: ChangeSeq::try_from(self.change_seq).stored(ENTITY, "change_seq")?,
        })
        .stored(ENTITY, "profile")?;
        if *profile.server() == server {
            Ok(profile)
        } else {
            Err(corrupt(ENTITY, "server_address"))
        }
    }
}

/// Tokens and source are stored together or not at all.
fn context_window_from(
    tokens: Option<i64>,
    source: Option<&str>,
) -> StoreResult<Option<ContextWindow>> {
    let (tokens, source) = match (tokens, source) {
        (None, None) => return Ok(None),
        (Some(tokens), Some(source)) => (tokens, source),
        _ => return Err(corrupt(ENTITY, "context_window_source")),
    };
    let tokens: u32 = int_from(tokens, ENTITY, "context_window_tokens")?;
    Ok(Some(ContextWindow {
        tokens: ContextWindowTokens::try_from(tokens).stored(ENTITY, "context_window_tokens")?,
        source: WindowSource::try_from(source).stored(ENTITY, "context_window_source")?,
    }))
}

#[track_caller]
fn reasoning_from(
    mode: &str,
    effort: Option<&str>,
    budget: Option<i64>,
) -> StoreResult<ReasoningConfig> {
    match (mode, effort, budget) {
        ("default", None, None) => Ok(ReasoningConfig::Default),
        ("off", None, None) => Ok(ReasoningConfig::Off),
        ("effort", Some(effort), None) => ReasoningEffort::try_from(effort)
            .stored(ENTITY, "reasoning_effort")
            .map(ReasoningConfig::Effort),
        ("budget", None, Some(budget)) => {
            let budget: u32 = int_from(budget, ENTITY, "reasoning_budget")?;
            ReasoningBudgetTokens::try_from(budget)
                .stored(ENTITY, "reasoning_budget")
                .map(ReasoningConfig::Budget)
        }
        _ => Err(corrupt(ENTITY, "reasoning_mode")),
    }
}
