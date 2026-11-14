//! Where a session's worktree comes from, resolved by master-runtime at activation.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use session::re_exports::ProjectId;
use worktree::{BranchName, FileLimits, RepositoryPath, WorktreePath};

/// The project repository and the session's worktree location (S3-1 §2.12).
///
/// A passive record: master-runtime fills it from the catalog when it activates the
/// session; `worktree` is `WorktreePath::in_session_dir` and `branch` is
/// `BranchName::for_session`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectWorkspace {
    /// The project, the `repo(project)` resource key.
    pub project_id: ProjectId,
    /// The project repository.
    pub repository: RepositoryPath,
    /// The branch the worktree starts from and `Apply` targets by default.
    pub default_branch: BranchName,
    /// The session's worktree branch.
    pub branch: BranchName,
    /// The session's worktree directory.
    pub worktree: WorktreePath,
    /// File bounds of the tools' confined handle.
    pub file_limits: FileLimits,
}
