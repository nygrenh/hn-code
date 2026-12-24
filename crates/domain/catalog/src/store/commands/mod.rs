//! Input records of [`MasterStore`](crate::MasterStore) commands. They are passive:
//! every invariant is carried by a field's type, and rules run inside the store's
//! transaction through this crate's `ensure_*` checks.
use crate::prelude::*;

use id_base::{InviteId, ServerAddress};

use crate::{
    BaseUrl, CommandDigest, CredentialRef, Device, DeviceName, IdempotencyClaim,
    IdempotencyCompletion, IdempotencyOutcome, IdempotencyRef, InviteCodeHash, InviteRejection,
    ModelName, ModelServerSettings, NewDevice, PageLimit, ProfileName, ProfileParams,
    ProjectEnvironment, ProjectName, ProviderSettings, RepoPath, Revision, RevokeOrigin,
    SecretState, SessionFilter, SessionSummary, TitleSearchQuery,
};

/// `RegisterProject`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RegisterProject {
    /// New project id.
    pub project_id: ProjectId,
    /// Display name.
    pub name: ProjectName,
    /// Canonical repository path, unique per master.
    pub repo_path: RepoPath,
    /// Who registers it.
    pub by: Actor,
    /// When.
    pub at: Timestamp,
}

/// `UpdateProject`; `None` leaves a field unchanged.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpdateProject {
    /// Target.
    pub project_id: ProjectId,
    /// Revision the caller saw.
    pub expected_revision: Revision,
    /// New name.
    pub name: Option<ProjectName>,
    /// When.
    pub at: Timestamp,
}

/// `ArchiveProject`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArchiveProject {
    /// Target.
    pub project_id: ProjectId,
    /// Who archives it.
    pub by: Actor,
    /// When.
    pub at: Timestamp,
}

/// `UnarchiveProject`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnarchiveProject {
    /// Target.
    pub project_id: ProjectId,
    /// Revision the caller saw.
    pub expected_revision: Revision,
    /// When.
    pub at: Timestamp,
}

/// Writes a changed [`ProjectEnvironment`] over the revision it was read with.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SaveEnvironment {
    /// The new state.
    pub environment: ProjectEnvironment,
    /// The revision that was read; `None` creates the row.
    pub expected: Option<Revision>,
}

/// Deletes a [`ProjectEnvironment`], which returns the project to the baseline.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClearEnvironment {
    /// Target.
    pub project_id: ProjectId,
    /// The revision that was read.
    pub expected: Revision,
    /// When.
    pub at: Timestamp,
}

/// Catalog tx1 of create (S3-3 §8.1).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreateSessionBegin {
    /// New session id.
    pub session_id: SessionId,
    /// Owning project.
    pub project_id: ProjectId,
    /// Placeholder from [`SessionSummary::initial`].
    pub summary: SessionSummary,
    /// Who creates it.
    pub created_by: Actor,
    /// When.
    pub created_at: Timestamp,
    /// The `pending` idempotency record, linked to `session_id` for recovery.
    pub claim: IdempotencyClaim,
}

/// Catalog tx2 of create.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreateSessionFinish {
    /// Target in `creating`.
    pub session_id: SessionId,
    /// Summary read from the new session database.
    pub summary: SessionSummary,
    /// Finishes the `pending` record.
    pub completion: IdempotencyCompletion,
}

/// Inserts an `active` row for an orphan session directory (S3-3 §8.4).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdoptSession {
    /// Session id from `session_meta`.
    pub session_id: SessionId,
    /// Project id from `session_meta`.
    pub project_id: ProjectId,
    /// Summary read from the session database.
    pub summary: SessionSummary,
    /// Creator from the session database.
    pub created_by: Actor,
    /// Creation time from the session database.
    pub created_at: Timestamp,
}

/// The catalog commit of `ArchiveSession`, after the actor closed its enqueue gate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArchiveSession {
    /// Target.
    pub session_id: SessionId,
    /// Who archives it.
    pub by: Actor,
    /// When.
    pub at: Timestamp,
}

/// `UnarchiveSession`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnarchiveSession {
    /// Target.
    pub session_id: SessionId,
}

/// Catalog tx1 of delete (S3-3 §8.3).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeleteSessionBegin {
    /// Target.
    pub session_id: SessionId,
    /// Who deletes it.
    pub by: Actor,
    /// When.
    pub at: Timestamp,
    /// The `pending` idempotency record, linked to `session_id` for recovery.
    pub claim: IdempotencyClaim,
}

/// Catalog tx2 of delete. Every `pending` record linked to the session completes with
/// `outcome` at `removed_at`; a resumed delete may have none left.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeleteSessionFinish {
    /// Target in `deleting`.
    pub session_id: SessionId,
    /// Who removed it, recorded on the tombstone.
    pub removed_by: Actor,
    /// When.
    pub removed_at: Timestamp,
    /// Outcome replayed to a retry of any linked record.
    pub outcome: IdempotencyOutcome,
}

/// A title search; results are ordered by last activity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TitleSearch {
    /// The query; the store matches [`TitleSearchQuery::like_pattern`].
    pub query: TitleSearchQuery,
    /// Which sessions are searched.
    pub filter: SessionFilter,
    /// Result bound.
    pub limit: PageLimit,
}

/// `RenameDevice`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RenameDevice {
    /// Target.
    pub device_id: DeviceId,
    /// New name.
    pub name: DeviceName,
}

/// `RevokeDevice`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RevokeDevice {
    /// Target.
    pub device_id: DeviceId,
    /// Who revokes it.
    pub by: Actor,
    /// When.
    pub at: Timestamp,
    /// Where the request came from; decides the last-device rule.
    pub origin: RevokeOrigin,
}

/// A `Pair` attempt, after the caller hashed the code with the invite's salt.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RedeemInvite {
    /// Target.
    pub invite_id: InviteId,
    /// Salted hash of the presented code.
    pub presented: InviteCodeHash,
    /// The device to record on success.
    pub device: NewDevice,
    /// When.
    pub at: Timestamp,
}

/// The durable result of a `Pair` attempt; a rejection may have burned an attempt.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RedeemOutcome {
    /// The device is recorded and the invite is used.
    Paired(Device),
    /// The invite refused the attempt.
    Rejected(InviteRejection),
}

/// `RevokeInvite`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CancelInvite {
    /// Target.
    pub invite_id: InviteId,
    /// When; decides whether the invite already expired.
    pub at: Timestamp,
}

/// `AddProfile`, after any secret was written to the key store.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AddProfile {
    /// New profile id.
    pub profile_id: ProfileId,
    /// Unique name.
    pub name: ProfileName,
    /// Provider kind and its settings.
    pub provider: ProviderSettings,
    /// Model name.
    pub model: ModelName,
    /// Endpoint override.
    pub base_url: Option<BaseUrl>,
    /// Optional parameters.
    pub params: ProfileParams,
    /// Secret reference.
    pub secret: SecretState,
    /// Who adds it.
    pub by: Actor,
    /// When.
    pub at: Timestamp,
}

/// `UpdateProfile`; `None` leaves a field unchanged. `base_url`, `params` and
/// `provider` take whole values, so `Some(None)` clears the endpoint override.
/// [`ModelProfile::apply_update`](crate::ModelProfile::apply_update) applies it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpdateProfile {
    /// Target.
    pub profile_id: ProfileId,
    /// Revision the caller saw.
    pub expected_revision: Revision,
    /// New name.
    pub name: Option<ProfileName>,
    /// New model.
    pub model: Option<ModelName>,
    /// New endpoint override.
    pub base_url: Option<Option<BaseUrl>>,
    /// New parameters.
    pub params: Option<ProfileParams>,
    /// New provider settings; the kind must stay the same.
    pub provider: Option<ProviderSettings>,
    /// Who changes it.
    pub by: Actor,
    /// When.
    pub at: Timestamp,
}

/// Starts a profile credential replacement after reserving an immutable alias.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BeginProfileCredentialReplacement {
    /// Target profile.
    pub profile_id: ProfileId,
    /// Candidate immutable alias, populated when reading pending intents.
    pub candidate: Option<CredentialRef>,
    /// Idempotency reference for the replacement.
    pub reference: IdempotencyRef,
    /// Digest of the validated replacement command.
    pub digest: CommandDigest,
    /// When the intent was created.
    pub at: Timestamp,
}

/// Publishes a candidate credential and retires the prior active alias.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublishProfileCredentialReplacement {
    /// Target profile.
    pub profile_id: ProfileId,
    /// Candidate immutable alias.
    pub candidate: CredentialRef,
    /// Idempotency reference.
    pub reference: IdempotencyRef,
    /// Who changed the profile.
    pub by: Actor,
    /// When the profile changed.
    pub at: Timestamp,
    /// Encoded profile id outcome.
    pub outcome: IdempotencyOutcome,
}

/// Aborts a pending replacement and schedules its candidate for deletion.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AbortProfileCredentialReplacement {
    /// Target profile.
    pub profile_id: ProfileId,
    /// When recovery performed the abort.
    pub at: Timestamp,
}

/// A durable credential retirement item.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RetiredCredential {
    /// Profile identity, never secret material.
    pub profile_id: ProfileId,
    /// Immutable alias to delete.
    pub credential: CredentialRef,
}

/// Records `SetProfileSecret`, after the secret was written to the key store.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SetProfileCredential {
    /// Target.
    pub profile_id: ProfileId,
    /// Alias of the stored secret.
    pub credential: CredentialRef,
    /// Who sets it.
    pub by: Actor,
    /// When.
    pub at: Timestamp,
}

/// `RemoveProfile`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RemoveProfile {
    /// Target.
    pub profile_id: ProfileId,
    /// Who removes it, recorded on the tombstone.
    pub by: Actor,
    /// When.
    pub at: Timestamp,
}

/// Replaces the settings of a model server; the last writer wins.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SetModelServer {
    /// Target.
    pub address: ServerAddress,
    /// The new settings.
    pub settings: ModelServerSettings,
}

/// The master-level profile selections; `None` clears one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MasterProfileSelection {
    /// Default profile of new sessions.
    pub default_profile: Option<ProfileId>,
    /// Profile used for automatic titles.
    pub title_profile: Option<ProfileId>,
}
