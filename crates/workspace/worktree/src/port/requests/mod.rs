//! Request and outcome values of the `Workspace` port.
use crate::prelude::*;

use crate::{BranchName, RepositoryPath, Revision, WorktreePath};

/// Creates or re-attaches a session worktree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PrepareRequest {
    repository: RepositoryPath,
    worktree: WorktreePath,
    branch: BranchName,
    base: Revision,
}

impl PrepareRequest {
    /// Describes the worktree at `worktree` on `branch`, created from `base`
    /// when the branch does not exist yet.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] on `worktree` when it equals or
    /// lies inside the repository path. No side effects.
    pub fn new(
        repository: RepositoryPath,
        worktree: WorktreePath,
        branch: BranchName,
        base: Revision,
    ) -> Result<Self, Error> {
        if worktree.as_path().starts_with(repository.as_path()) {
            return Err(worktree_err!(
                InvalidRequest { field: "worktree" },
                "worktree path lies inside the repository"
            ));
        }
        Ok(Self {
            repository,
            worktree,
            branch,
            base,
        })
    }

    /// Returns the project repository.
    pub const fn repository(&self) -> &RepositoryPath {
        &self.repository
    }

    /// Returns the worktree location.
    pub const fn worktree(&self) -> &WorktreePath {
        &self.worktree
    }

    /// Returns the session branch.
    pub const fn branch(&self) -> &BranchName {
        &self.branch
    }

    /// Returns the start revision for a new branch.
    pub const fn base(&self) -> &Revision {
        &self.base
    }
}

/// What [`crate::Workspace::prepare`] had to do.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PrepareOutcome {
    /// Branch and worktree were created from the base.
    Created,
    /// The branch existed; the worktree was (re-)added for it.
    Reattached,
    /// The worktree was already registered on the branch; nothing changed.
    Existing,
}

/// A prepared session worktree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PreparedWorkspace {
    worktree: WorktreePath,
    branch: BranchName,
    base: Revision,
    head: Revision,
    outcome: PrepareOutcome,
}

impl PreparedWorkspace {
    /// Assembles the result of a prepare.
    pub const fn new(
        worktree: WorktreePath,
        branch: BranchName,
        base: Revision,
        head: Revision,
        outcome: PrepareOutcome,
    ) -> Self {
        Self {
            worktree,
            branch,
            base,
            head,
            outcome,
        }
    }

    /// Returns the worktree location.
    pub const fn worktree(&self) -> &WorktreePath {
        &self.worktree
    }

    /// Returns the session branch.
    pub const fn branch(&self) -> &BranchName {
        &self.branch
    }

    /// Returns the requested base revision.
    pub const fn base(&self) -> &Revision {
        &self.base
    }

    /// Returns the worktree HEAD after the prepare.
    pub const fn head(&self) -> &Revision {
        &self.head
    }

    /// Returns what the prepare did.
    pub const fn outcome(&self) -> PrepareOutcome {
        self.outcome
    }
}

/// The result of [`crate::Workspace::commit`].
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum CommitOutcome {
    /// A commit was created; this is the new HEAD.
    Committed(Revision),
    /// Nothing was staged after `add --all`; HEAD is unchanged.
    NothingToCommit(Revision),
}

impl CommitOutcome {
    /// Returns HEAD after the call.
    pub const fn head(&self) -> &Revision {
        match self {
            Self::Committed(head) | Self::NothingToCommit(head) => head,
        }
    }
}

/// Fast-forwards a project branch to a workspace revision.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApplyRequest {
    repository: RepositoryPath,
    target: BranchName,
    revision: Revision,
}

impl ApplyRequest {
    /// Describes fast-forwarding `target` in `repository` to `revision`.
    pub const fn new(repository: RepositoryPath, target: BranchName, revision: Revision) -> Self {
        Self {
            repository,
            target,
            revision,
        }
    }

    /// Returns the project repository.
    pub const fn repository(&self) -> &RepositoryPath {
        &self.repository
    }

    /// Returns the branch that moves.
    pub const fn target(&self) -> &BranchName {
        &self.target
    }

    /// Returns the revision the branch moves to.
    pub const fn revision(&self) -> &Revision {
        &self.revision
    }
}

/// The result of [`crate::Workspace::apply`].
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum ApplyOutcome {
    /// The target moved from `from` to `to`.
    FastForwarded {
        /// The target's previous tip.
        from: Revision,
        /// The target's new tip, the requested revision.
        to: Revision,
    },
    /// The revision was already reachable from the target; nothing changed.
    AlreadyApplied {
        /// The target's tip.
        head: Revision,
    },
}

/// Removes a session worktree and its branch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemoveRequest {
    repository: RepositoryPath,
    worktree: WorktreePath,
    branch: BranchName,
}

impl RemoveRequest {
    /// Describes removing `worktree` and deleting `branch` in `repository`.
    pub const fn new(
        repository: RepositoryPath,
        worktree: WorktreePath,
        branch: BranchName,
    ) -> Self {
        Self {
            repository,
            worktree,
            branch,
        }
    }

    /// Returns the project repository.
    pub const fn repository(&self) -> &RepositoryPath {
        &self.repository
    }

    /// Returns the worktree location.
    pub const fn worktree(&self) -> &WorktreePath {
        &self.worktree
    }

    /// Returns the session branch.
    pub const fn branch(&self) -> &BranchName {
        &self.branch
    }
}

/// What [`crate::Workspace::remove`] found and removed.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct RemoveOutcome {
    /// Whether a registered worktree was removed.
    pub worktree_removed: bool,
    /// Whether the branch existed and was deleted.
    pub branch_deleted: bool,
}

/// Which commit [`crate::Workspace::revision`] resolves.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RevisionTarget {
    /// HEAD of a worktree.
    WorktreeHead(WorktreePath),
    /// The tip of a local branch, such as the project's default branch.
    Branch {
        /// The repository holding the branch.
        repository: RepositoryPath,
        /// The branch.
        branch: BranchName,
    },
}

/// What [`crate::Workspace::probe`] found at a repository path.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepositoryInfo {
    toplevel: RepositoryPath,
    head_branch: Option<BranchName>,
    head: Option<Revision>,
}

impl RepositoryInfo {
    /// Assembles probe results.
    pub const fn new(
        toplevel: RepositoryPath,
        head_branch: Option<BranchName>,
        head: Option<Revision>,
    ) -> Self {
        Self {
            toplevel,
            head_branch,
            head,
        }
    }

    /// Returns the canonical top-level directory of the working tree.
    pub const fn toplevel(&self) -> &RepositoryPath {
        &self.toplevel
    }

    /// Returns the checked-out branch, or `None` for a detached HEAD.
    pub const fn head_branch(&self) -> Option<&BranchName> {
        self.head_branch.as_ref()
    }

    /// Returns HEAD, or `None` in a repository without commits.
    pub const fn head(&self) -> Option<&Revision> {
        self.head.as_ref()
    }
}
