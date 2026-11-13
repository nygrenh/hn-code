//! Model profiles and keys (0x03xx, S3-2 §3.4). Secrets are put-only.
use crate::prelude::*;

use id_base::{IdempotencyKey, ProfileId};
use serde::{Deserialize, Serialize};

use crate::secret::WriteOnlySecret;
use crate::types::{
    Ext, HasSecret, MAX_NAME, ReasoningLevel, Replayed, UnixMillis, WireActor, ext_list, name,
};
use crate::validate::{list, opt_text, text};

const MAX_PROVIDER_KIND: usize = 32;
const MAX_MODEL: usize = 128;
const MAX_BASE_URL: usize = 512;
const MAX_PROFILES: usize = 128;

/// Model call parameters; `None` = provider default.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileParamsW {
    /// Output token cap.
    pub max_output_tokens: Option<u32>,
    /// Temperature × 1000 (no floats on the wire).
    pub temperature_milli: Option<u16>,
    /// Reasoning effort.
    pub reasoning: Option<ReasoningLevel>,
}

/// Profile metadata; never the secret.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileInfo {
    /// The profile.
    pub profile_id: ProfileId,
    /// Name, at most 64 bytes.
    pub name: String,
    /// Provider kind, at most 32 bytes.
    pub provider_kind: String,
    /// Model, at most 128 bytes.
    pub model: String,
    /// Custom base URL, at most 512 bytes.
    pub base_url: Option<String>,
    /// Parameters.
    pub params: ProfileParamsW,
    /// Whether a secret is stored.
    pub has_secret: HasSecret,
    /// Sessions using it as default.
    pub used_by_sessions: u32,
    /// Revision for `UpdateProfile` preconditions.
    pub revision: u32,
    /// Last editor.
    pub updated_by: WireActor,
    /// Last edit time.
    pub updated_at_ms: UnixMillis,
    /// Extensions.
    pub ext: Vec<Ext>,
}

impl Validate for ProfileInfo {
    fn validate(&self) -> Result<(), Error> {
        name("name", &self.name)?;
        text("provider_kind", &self.provider_kind, 1, MAX_PROVIDER_KIND)?;
        text("model", &self.model, 1, MAX_MODEL)?;
        opt_text("base_url", self.base_url.as_deref(), 1, MAX_BASE_URL)?;
        ext_list(&self.ext)
    }
}

/// Lists profiles (master scope) (0x0301).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListProfiles {}

/// Profile listing (0x0302).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileList {
    /// At most 128 profiles.
    pub profiles: Vec<ProfileInfo>,
    /// Profile used for auto-titles.
    pub title_profile: Option<ProfileId>,
}

impl Validate for ProfileList {
    fn validate(&self) -> Result<(), Error> {
        list("profiles", &self.profiles, 0, MAX_PROFILES)
    }
}

/// Adds a profile; the secret is stored before the metadata (0x0303).
#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddProfile {
    /// Name, 1..64 bytes.
    pub name: String,
    /// Provider kind, 1..32 bytes.
    pub provider_kind: String,
    /// Model, 1..128 bytes.
    pub model: String,
    /// Custom base URL.
    pub base_url: Option<String>,
    /// Parameters.
    pub params: ProfileParamsW,
    /// API key, put-only.
    pub secret: Option<WriteOnlySecret>,
    /// Idempotency key; the digest covers secret presence only.
    pub idempotency_key: IdempotencyKey,
}

impl Validate for AddProfile {
    fn validate(&self) -> Result<(), Error> {
        name("name", &self.name)?;
        text("provider_kind", &self.provider_kind, 1, MAX_PROVIDER_KIND)?;
        text("model", &self.model, 1, MAX_MODEL)?;
        opt_text("base_url", self.base_url.as_deref(), 1, MAX_BASE_URL)?;
        self.secret.validate()
    }
}

/// Answer to profile mutations (0x0304).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileUpdated {
    /// The profile after the change.
    pub profile: ProfileInfo,
    /// Replay marker.
    pub replayed: Replayed,
}

impl Validate for ProfileUpdated {
    fn validate(&self) -> Result<(), Error> {
        self.profile.validate()
    }
}

/// How `UpdateProfile` changes the base URL. Variant order is append-only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum BaseUrlChoice {
    /// Unchanged.
    Keep,
    /// Set to this URL.
    Set(String),
    /// Use the provider default.
    Clear,
}

/// Updates a profile; `None`/`Keep` fields are unchanged (0x0305).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateProfile {
    /// The profile.
    pub profile_id: ProfileId,
    /// Revision precondition.
    pub expected_revision: u32,
    /// New name.
    pub name: Option<String>,
    /// New model.
    pub model: Option<String>,
    /// Base URL change.
    pub base_url: BaseUrlChoice,
    /// New parameters.
    pub params: Option<ProfileParamsW>,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
}

impl Validate for UpdateProfile {
    fn validate(&self) -> Result<(), Error> {
        opt_text("name", self.name.as_deref(), 1, MAX_NAME)?;
        opt_text("model", self.model.as_deref(), 1, MAX_MODEL)?;
        match &self.base_url {
            BaseUrlChoice::Set(url) => text("base_url", url, 1, MAX_BASE_URL),
            BaseUrlChoice::Keep | BaseUrlChoice::Clear => Ok(()),
        }
    }
}

/// Replaces a profile's API key (0x0307).
#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetProfileSecret {
    /// The profile.
    pub profile_id: ProfileId,
    /// API key, put-only.
    pub secret: WriteOnlySecret,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
}

impl Validate for SetProfileSecret {
    fn validate(&self) -> Result<(), Error> {
        self.secret.validate()
    }
}

/// Removes a profile and its key-store entry (0x0309).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveProfile {
    /// The profile.
    pub profile_id: ProfileId,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
}

/// Answer to `RemoveProfile` (0x030A).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileRemoved {
    /// The profile.
    pub profile_id: ProfileId,
    /// Replay marker.
    pub replayed: Replayed,
}

no_bounds!(ProfileParamsW, ListProfiles, RemoveProfile, ProfileRemoved);

wire_body! {
    ListProfiles => LIST_PROFILES,
    ProfileList => PROFILE_LIST,
    AddProfile => ADD_PROFILE,
    ProfileUpdated => PROFILE_UPDATED,
    UpdateProfile => UPDATE_PROFILE,
    SetProfileSecret => SET_PROFILE_SECRET,
    RemoveProfile => REMOVE_PROFILE,
    ProfileRemoved => PROFILE_REMOVED,
}
