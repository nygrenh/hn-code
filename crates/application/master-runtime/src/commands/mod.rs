//! The runtime's domain commands and their results. Protocol DTOs convert into these
//! in `hn-code-master-endpoint`; the acting `Actor` is never part of a command.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{fmt, path::PathBuf};

use catalog::{
    BaseUrl, BranchName, Device, Invite, InviteCode, InviteLabel, InviteRejection, InviteTtl,
    ModelName, NewDevice, ProfileName, ProfileParams, ProjectName, ProviderSettings, Revision,
};
use id_base::{InviteId, MasterId, ProfileId, ProjectId};
use key_store::WriteOnlySecret;
use work_queue::{Mode, Title};

/// A command's result and whether it replayed an earlier run with the same key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandOutcome<T> {
    /// The result.
    pub value: T,
    /// The idempotency key was seen before with the same command.
    pub replayed: bool,
}

/// `CreateSession`: a catalog row and a session database, without a worktree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreateSession {
    /// The owning project.
    pub project_id: ProjectId,
    /// An initial title.
    pub title: Option<Title>,
    /// The initial mode.
    pub mode: Mode,
    /// The default profile; `None` takes the master default.
    pub default_profile: Option<ProfileId>,
}

/// `RegisterProject`: a local git repository. Project names are unique, archived
/// projects included; a taken name is `Conflict{name}`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RegisterProject {
    /// An absolute path to the repository; it is canonicalized.
    pub repo_path: PathBuf,
    /// A display name; `None` takes the directory name.
    pub name: Option<ProjectName>,
}

/// `UpdateProject`: renames a project or changes its default branch. At least one field
/// must change, the project must not be archived and a new name must be free.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpdateProject {
    /// The project.
    pub project_id: ProjectId,
    /// The revision the caller edited.
    pub expected_revision: Revision,
    /// A new name; `None` keeps it.
    pub name: Option<ProjectName>,
    /// A new default branch; `None` keeps it.
    pub default_branch: Option<BranchName>,
}

/// `AddProfile`. `Debug` redacts the secret.
pub struct AddProfile {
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
    /// The provider key, stored in the key store and never returned.
    pub secret: Option<WriteOnlySecret>,
}

impl fmt::Debug for AddProfile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AddProfile")
            .field("name", &self.name)
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("base_url", &self.base_url)
            .field("params", &self.params)
            .field("has_secret", &self.secret.is_some())
            .finish()
    }
}

/// `UpdateProfile`: `None` keeps a field. `base_url`, `params` and `provider` take whole
/// values, so `Some(None)` clears the endpoint override; the kind cannot change.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpdateProfile {
    /// The profile.
    pub profile_id: ProfileId,
    /// The revision the caller edited.
    pub expected_revision: Revision,
    /// A new name.
    pub name: Option<ProfileName>,
    /// A new model.
    pub model: Option<ModelName>,
    /// A new endpoint override.
    pub base_url: Option<Option<BaseUrl>>,
    /// New parameters.
    pub params: Option<ProfileParams>,
    /// New provider settings of the same kind.
    pub provider: Option<ProviderSettings>,
}

/// `CreateInvite`, from a paired device or the local `hn-code-master invite`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreateInvite {
    /// A free-form label.
    pub label: InviteLabel,
    /// The lifetime, at most 15 minutes.
    pub ttl: InviteTtl,
}

/// A created invite: what a QR code or `hn-code://pair` link carries.
///
/// `code` is present only on the first run: the plaintext code is never stored, so a
/// replay cannot return it. `Debug` redacts it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InviteCreated {
    /// The stored invite, with its salted hash only.
    pub invite: Invite,
    /// The one-time code.
    pub code: Option<InviteCode>,
    /// The master the invite pairs with.
    pub master_id: MasterId,
    /// The master's Noise static public key.
    pub master_static_pub: [u8; 32],
}

/// A `Pair` attempt on an unpaired connection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PairRequest {
    /// The invite named by the link.
    pub invite_id: InviteId,
    /// The presented code.
    pub code: InviteCode,
    /// The device to record; its key is the connection's static key.
    pub device: NewDevice,
}

/// The result of a `Pair` attempt. The wire reports every rejection uniformly.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PairOutcome {
    /// The device is recorded and the invite used.
    Paired(Device),
    /// The attempt was refused; a wrong code burned an attempt.
    Rejected(InviteRejection),
}
