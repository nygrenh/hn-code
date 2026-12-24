//! Model-profile metadata (S3-1 §2.11). Secrets stay in the key store; no type in
//! this module can hold one.
use crate::prelude::*;

use id_base::ServerAddress;

use crate::{Precondition, Revision, UpdateProfile};

pub use openrouter::{
    DataCollection, FallbackModels, FallbackPolicy, LatencyMillis, MAX_FALLBACK_MODELS,
    MAX_ROUTING_PROVIDERS, MaxPrice, OpenRouterSettings, ParameterPolicy, ProviderRouting,
    ProviderRoutingParts, ProviderSlug, Quantization, RetentionPolicy, RoutingSort, SortBy,
    SortPartition, TokensPerSecond,
};
pub use provider::{ProviderKind, ProviderSettings};
pub use reasoning::{ReasoningBudgetTokens, ReasoningConfig, ReasoningEffort, ReasoningVisibility};
pub use values::{
    BaseUrl, ContextWindow, ContextWindowTokens, CredentialRef, MaxOutputTokens, ModelName,
    ProfileName, TemperatureMilli, WindowSource,
};

mod openrouter;
mod provider;
mod reasoning;
mod rules;
mod values;

/// Whether a profile has a secret, and which key-store entry holds it.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum SecretState {
    /// No secret is configured.
    None,
    /// The key store holds a secret under this alias.
    Set(CredentialRef),
}

/// Optional model parameters.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct ProfileParams {
    /// Upper bound on a model reply.
    pub max_output_tokens: Option<MaxOutputTokens>,
    /// The model's context window; `None` when unknown.
    pub context_window: Option<ContextWindow>,
    /// Temperature in milli-units.
    pub temperature_milli: Option<TemperatureMilli>,
    /// How the model reasons.
    pub reasoning: ReasoningConfig,
    /// Whether reasoning text is returned.
    pub reasoning_visibility: ReasoningVisibility,
}

/// The fields of a [`ModelProfile`], validated together on construction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelProfileParts {
    /// Profile id.
    pub profile_id: ProfileId,
    /// Unique name.
    pub name: ProfileName,
    /// Provider kind and its settings; the kind is immutable.
    pub provider: ProviderSettings,
    /// Model name.
    pub model: ModelName,
    /// Endpoint override.
    pub base_url: Option<BaseUrl>,
    /// Optional parameters.
    pub params: ProfileParams,
    /// Secret reference.
    pub secret: SecretState,
    /// Who created it.
    pub created_by: Actor,
    /// When it was created.
    pub created_at: Timestamp,
    /// Who changed it last.
    pub updated_by: Actor,
    /// When it changed last.
    pub updated_at: Timestamp,
    /// Optimistic-concurrency revision.
    pub revision: Revision,
    /// Feed position of the last change.
    pub change_seq: ChangeSeq,
}

/// Validated model-profile metadata.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelProfile {
    parts: ModelProfileParts,
    server: ServerAddress,
}

/// What references a profile; each reference blocks removal.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct ProfileUsage {
    /// Sessions whose default is this profile.
    pub session_defaults: u32,
    /// Selected as `master_metadata.default_profile_id`.
    pub is_master_default: bool,
    /// Selected as `master_metadata.title_profile_id`.
    pub is_title_profile: bool,
}

/// A profile as listed, with its usage count.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProfileListing {
    /// The metadata.
    pub profile: ModelProfile,
    /// Sessions whose default is this profile.
    pub used_by_sessions: u32,
}

impl ModelProfile {
    /// Validates a profile, including the rules of its provider kind.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Corrupt`] when the credential reference names another
    /// profile's key; [`ErrorKind::Invalid`] on `reasoning` when the kind does not
    /// support the reasoning settings, on `fallback_models` when a fallback is the
    /// primary model, and on `base_url` when it names no server.
    pub fn from_parts(parts: ModelProfileParts) -> Result<Self, Error> {
        if let SecretState::Set(credential) = &parts.secret
            && !credential.belongs_to(parts.profile_id)
        {
            return Err(catalog_err!(
                Corrupt {
                    entity: CatalogEntity::Profile,
                    detail: "credential reference names another profile"
                },
                "credential reference names another profile"
            ));
        }
        rules::check_provider(&parts)?;
        let server = ServerAddress::of_url(base_url(&parts)).map_err(|error| {
            catalog_err!(
                Invalid { field: "base_url" },
                "base url names no server",
                error
            )
        })?;
        Ok(Self { parts, server })
    }

    /// Applies `update`'s changes and revalidates. The caller checks the revision
    /// first and bumps it and the audit fields after. A provider replaces the whole
    /// settings value.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Invalid`] on `provider_kind` when the update changes the
    /// kind, or any [`ModelProfile::from_parts`] error of the result.
    pub fn apply_update(self, update: &UpdateProfile) -> Result<Self, Error> {
        let mut parts = self.parts;
        if let Some(provider) = &update.provider {
            if provider.kind() != parts.provider.kind() {
                return Err(catalog_err!(
                    Invalid {
                        field: "provider_kind"
                    },
                    "a profile's provider kind cannot change"
                ));
            }
            parts.provider = provider.clone();
        }
        if let Some(name) = &update.name {
            parts.name = name.clone();
        }
        if let Some(model) = &update.model {
            parts.model = model.clone();
        }
        if let Some(base_url) = &update.base_url {
            parts.base_url = base_url.clone();
        }
        if let Some(params) = update.params {
            parts.params = params;
        }
        Self::from_parts(parts)
    }

    /// Returns the validated fields.
    #[must_use]
    pub const fn parts(&self) -> &ModelProfileParts {
        &self.parts
    }

    /// Returns the validated fields by value.
    #[must_use]
    pub fn into_parts(self) -> ModelProfileParts {
        self.parts
    }

    /// Returns the base URL requests go to: the profile's own or the usual one of its kind.
    #[must_use]
    pub fn base_url(&self) -> &str {
        base_url(&self.parts)
    }

    /// Returns the model server that [`Self::base_url`] reaches.
    #[must_use]
    pub const fn server(&self) -> &ServerAddress {
        &self.server
    }

    /// Returns whether a secret is configured; the only secret fact clients see.
    #[must_use]
    pub const fn has_secret(&self) -> bool {
        matches!(self.parts.secret, SecretState::Set(_))
    }

    /// Checks an update's expected revision.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Conflict`] on `revision` when `expected` is stale.
    pub fn ensure_revision(&self, expected: Revision) -> Result<(), Error> {
        if self.parts.revision != expected {
            return Err(catalog_err!(
                Conflict {
                    entity: CatalogEntity::Profile,
                    field: "revision"
                },
                "profile revision is stale"
            ));
        }
        Ok(())
    }
}

fn base_url(parts: &ModelProfileParts) -> &str {
    parts
        .base_url
        .as_ref()
        .map_or(parts.provider.kind().usual_base_url(), BaseUrl::as_str)
}

impl ProfileUsage {
    /// Returns the total number of references.
    #[must_use]
    pub fn count(self) -> u32 {
        self.session_defaults
            .saturating_add(u32::from(self.is_master_default))
            .saturating_add(u32::from(self.is_title_profile))
    }

    /// The removal rule: nothing may reference the profile.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::PreconditionFailed`] with [`Precondition::ProfileInUse`].
    pub fn ensure_removable(self) -> Result<(), Error> {
        let count = self.count();
        if count > 0 {
            return Err(catalog_err!(
                PreconditionFailed {
                    reason: Precondition::ProfileInUse { count }
                },
                "profile is in use"
            ));
        }
        Ok(())
    }
}
