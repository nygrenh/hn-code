//! Resources and their fixed global acquisition order (S3-1 §2.4).
use crate::prelude::*;

use std::collections::BTreeMap;

use id_base::{ProfileId, ProjectId};

use crate::{TurnPayload, WorkspacePayload, text::invalid_value};

pub use table::{Holding, ResourceCapacity, ResourceTable};

mod table;

text_enum!(
    /// The resource kinds, in the fixed acquisition order.
    ResourceKind, "resource" {
        /// The session worktree.
        Worktree = "worktree",
        /// A project repository.
        Repo = "repo",
        /// A process slot.
        Process = "process",
        /// A model call slot.
        Model = "model",
        /// The session's executing slot.
        SessionActive = "session_active",
    }
);

text_enum!(
    /// How a resource is held.
    ResourceMode, "mode" {
        /// Read access to the worktree.
        Shared = "shared",
        /// Sole access.
        Exclusive = "exclusive",
        /// One slot of a counted resource.
        Counted = "counted",
    }
);

/// One resource. The derived order is the global acquisition order, so every
/// [`ResourceSet`] acquires worktree, repo, process, model, then session-active.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Resource {
    /// The session worktree.
    Worktree,
    /// A project repository.
    Repo(ProjectId),
    /// The master's process slots.
    Process,
    /// The call slots of one model profile.
    Model(ProfileId),
    /// The master's executing-session slots.
    SessionActive,
}

impl Resource {
    /// Returns the kind.
    pub fn kind(&self) -> ResourceKind {
        match self {
            Self::Worktree => ResourceKind::Worktree,
            Self::Repo(_) => ResourceKind::Repo,
            Self::Process => ResourceKind::Process,
            Self::Model(_) => ResourceKind::Model,
            Self::SessionActive => ResourceKind::SessionActive,
        }
    }
}

/// A resource with a mode that resource supports.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ResourceRequest {
    resource: Resource,
    mode: ResourceMode,
}

impl ResourceRequest {
    /// Validates a stored pair.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidValue`] when the resource has no such mode.
    pub fn new(resource: Resource, mode: ResourceMode) -> Result<Self, Error> {
        let supported = match resource {
            Resource::Worktree => matches!(mode, ResourceMode::Shared | ResourceMode::Exclusive),
            Resource::Repo(_) => mode == ResourceMode::Exclusive,
            Resource::Process | Resource::Model(_) | Resource::SessionActive => {
                mode == ResourceMode::Counted
            }
        };
        if supported {
            Ok(Self { resource, mode })
        } else {
            Err(invalid_value("resource_mode"))
        }
    }

    /// Requests the worktree for reading.
    pub const fn worktree_shared() -> Self {
        Self::known(Resource::Worktree, ResourceMode::Shared)
    }

    /// Requests the worktree for writing.
    pub const fn worktree_exclusive() -> Self {
        Self::known(Resource::Worktree, ResourceMode::Exclusive)
    }

    /// Requests a project repository.
    pub const fn repo(project: ProjectId) -> Self {
        Self::known(Resource::Repo(project), ResourceMode::Exclusive)
    }

    /// Requests a process slot.
    pub const fn process() -> Self {
        Self::known(Resource::Process, ResourceMode::Counted)
    }

    /// Requests a model call slot.
    pub const fn model(profile: ProfileId) -> Self {
        Self::known(Resource::Model(profile), ResourceMode::Counted)
    }

    /// Requests the session's executing slot.
    pub const fn session_active() -> Self {
        Self::known(Resource::SessionActive, ResourceMode::Counted)
    }

    const fn known(resource: Resource, mode: ResourceMode) -> Self {
        Self { resource, mode }
    }

    /// Returns the resource.
    pub const fn resource(&self) -> &Resource {
        &self.resource
    }

    /// Returns the mode.
    pub const fn mode(&self) -> ResourceMode {
        self.mode
    }
}

/// Resources acquired together, one request per resource, in acquisition order.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct ResourceSet(Vec<ResourceRequest>);

impl ResourceSet {
    /// Sorts requests into acquisition order; the stronger mode wins a duplicate.
    pub fn new(requests: impl IntoIterator<Item = ResourceRequest>) -> Self {
        let mut modes = BTreeMap::new();
        for request in requests {
            modes
                .entry(request.resource)
                .and_modify(|mode: &mut ResourceMode| *mode = (*mode).max(request.mode))
                .or_insert(request.mode);
        }
        Self(
            modes
                .into_iter()
                .map(|(resource, mode)| ResourceRequest { resource, mode })
                .collect(),
        )
    }

    /// Returns `true` for an empty set.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns the requests in acquisition order.
    pub fn iter(&self) -> impl Iterator<Item = &ResourceRequest> {
        self.0.iter()
    }

    /// Returns `true` when the set holds exactly `request`.
    pub fn contains(&self, request: &ResourceRequest) -> bool {
        self.0.contains(request)
    }

    pub(crate) fn requests_worktree(&self) -> bool {
        self.0
            .iter()
            .any(|request| request.resource == Resource::Worktree)
    }

    pub(crate) fn requests_exclusive_worktree(&self) -> bool {
        self.contains(&ResourceRequest::worktree_exclusive())
    }
}

impl<'a> IntoIterator for &'a ResourceSet {
    type Item = &'a ResourceRequest;
    type IntoIter = std::slice::Iter<'a, ResourceRequest>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl IntoIterator for ResourceSet {
    type Item = ResourceRequest;
    type IntoIter = std::vec::IntoIter<ResourceRequest>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

/// Returns what an item holds for its whole run (S3-1 §2.4 rule 2).
///
/// Turns take the worktree and model slots per tool call and per round, so
/// they admit with `session-active` alone. Holding a process or repo from
/// admission keeps a workspace item from waiting while it holds the worktree.
pub fn admission_resources(payload: &ItemPayload, project: ProjectId) -> ResourceSet {
    let session = ResourceRequest::session_active();
    let worktree = ResourceRequest::worktree_exclusive();
    match payload {
        ItemPayload::Control(_) => ResourceSet::default(),
        ItemPayload::Turn(
            TurnPayload::Turn(_)
            | TurnPayload::Regenerate { .. }
            | TurnPayload::EditAndResend { .. }
            | TurnPayload::SetPolicy(_)
            | TurnPayload::SetActiveBranch { .. },
        )
        | ItemPayload::Background(_) => ResourceSet::new([session]),
        ItemPayload::Workspace(WorkspacePayload::Execute(_)) => {
            ResourceSet::new([worktree, ResourceRequest::process(), session])
        }
        ItemPayload::Workspace(WorkspacePayload::Commit { .. }) => {
            ResourceSet::new([worktree, session])
        }
        ItemPayload::Workspace(WorkspacePayload::Apply { .. }) => {
            ResourceSet::new([worktree, ResourceRequest::repo(project), session])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_set_supports_borrowed_and_owned_iteration() {
        let set = ResourceSet::new([
            ResourceRequest::session_active(),
            ResourceRequest::worktree_exclusive(),
        ]);
        let borrowed: Vec<_> = (&set).into_iter().collect();
        assert_eq!(borrowed, set.iter().collect::<Vec<_>>());
        let owned: Vec<_> = set.into_iter().collect();
        assert_eq!(owned.len(), 2);
    }
}
