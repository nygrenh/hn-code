//! Model-profile metadata (S3-1 §2.11). Secrets stay in the key store; no type in
//! this module can hold one.
use crate::prelude::*;

use crate::{Precondition, Revision};

pub use values::{
    BaseUrl, ContextWindowTokens, CredentialRef, MaxOutputTokens, ModelName, ProfileName,
    ProviderKind, TemperatureMilli,
};

mod values;

/// Provider reasoning effort.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ReasoningEffort {
    /// Low effort.
    Low,
    /// Medium effort.
    Medium,
    /// High effort.
    High,
}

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
    /// The model's context window.
    pub context_window_tokens: Option<ContextWindowTokens>,
    /// Temperature in milli-units.
    pub temperature_milli: Option<TemperatureMilli>,
    /// Reasoning effort.
    pub reasoning_effort: Option<ReasoningEffort>,
}

/// The fields of a [`ModelProfile`], validated together on construction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelProfileParts {
    /// Profile id.
    pub profile_id: ProfileId,
    /// Unique name.
    pub name: ProfileName,
    /// Provider factory name.
    pub provider_kind: ProviderKind,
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
    /// Validates a stored profile.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Corrupt`] when the credential reference names another
    /// profile's key.
    pub fn from_parts(parts: ModelProfileParts) -> Result<Self, Error> {
        if let SecretState::Set(credential) = &parts.secret
            && *credential != CredentialRef::for_profile(parts.profile_id)
        {
            return Err(catalog_err!(
                Corrupt {
                    entity: CatalogEntity::Profile,
                    detail: "credential reference names another profile"
                },
                "credential reference names another profile"
            ));
        }
        Ok(Self { parts })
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
