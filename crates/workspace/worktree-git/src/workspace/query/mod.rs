//! Read-only queries: probe, revision resolution and shared lookups.
use crate::prelude::*;

use super::invalid_output;
use crate::git::{QUERY_OUTPUT_BYTES, Stdout, WorktreeEntry, os, parse_worktree_list};
use std::path::{Path, PathBuf};
use worktree::{
    BranchName, OperationControl, RepositoryInfo, RepositoryPath, Revision, RevisionTarget,
};

/// Bound for `worktree list` output; one entry per session worktree.
const WORKTREE_LIST_BYTES: usize = 4 * 1024 * 1024;

impl GitWorkspace {
    pub(super) async fn probe_repository(
        &self,
        path: &RepositoryPath,
        control: &OperationControl,
    ) -> Result<RepositoryInfo, Error> {
        let canonical = self.require_repository(path.as_path(), control).await?;
        let toplevel = self
            .git
            .run(
                path.as_path(),
                &[os("rev-parse"), os("--show-toplevel")],
                control,
                Stdout::Capture(QUERY_OUTPUT_BYTES),
            )
            .await?;
        let toplevel = PathBuf::from(toplevel.text()?);
        if canonicalize(&toplevel).await? != canonical {
            return Err(worktree_git_err!(
                NotARepository,
                "path is inside a repository, not its top level"
            ));
        }
        let branch = self
            .git
            .run(
                path.as_path(),
                &[os("symbolic-ref"), os("--quiet"), os("--short"), os("HEAD")],
                control,
                Stdout::Capture(QUERY_OUTPUT_BYTES),
            )
            .await?;
        let head_branch = if branch.status.success() {
            BranchName::new(branch.text()?).ok()
        } else {
            None
        };
        let head = self.verify_commit(path.as_path(), "HEAD", control).await?;
        let toplevel = RepositoryPath::new(canonical).map_err(invalid_output)?;
        Ok(RepositoryInfo::new(toplevel, head_branch, head))
    }

    pub(super) async fn resolve(
        &self,
        target: &RevisionTarget,
        control: &OperationControl,
    ) -> Result<Revision, Error> {
        match target {
            RevisionTarget::WorktreeHead(worktree) => {
                self.require_worktree(worktree.as_path()).await?;
                self.head(worktree.as_path(), control).await
            }
            RevisionTarget::Branch { repository, branch } => {
                self.require_repository(repository.as_path(), control)
                    .await?;
                self.branch_tip(repository.as_path(), branch, control)
                    .await?
                    .ok_or_else(|| worktree_git_err!(NotFound, "branch does not exist"))
            }
        }
    }

    /// Requires a git working tree at `path` and returns its canonical path.
    pub(super) async fn require_repository(
        &self,
        path: &Path,
        control: &OperationControl,
    ) -> Result<PathBuf, Error> {
        let canonical = match tokio::fs::canonicalize(path).await {
            Ok(canonical) if is_directory(&canonical).await => canonical,
            Ok(_) | Err(_) => {
                return Err(worktree_git_err!(
                    NotARepository,
                    "repository path is not a directory"
                ));
            }
        };
        let inside = self
            .git
            .run(
                path,
                &[os("rev-parse"), os("--is-inside-work-tree")],
                control,
                Stdout::Capture(QUERY_OUTPUT_BYTES),
            )
            .await?;
        if !inside.status.success() || inside.text()? != "true" {
            return Err(worktree_git_err!(
                NotARepository,
                "path is not a git working tree"
            ));
        }
        Ok(canonical)
    }

    /// Requires the worktree directory to exist.
    pub(super) async fn require_worktree(&self, path: &Path) -> Result<(), Error> {
        if is_directory(path).await {
            Ok(())
        } else {
            Err(worktree_git_err!(NotFound, "worktree does not exist"))
        }
    }

    /// Resolves HEAD of a working tree.
    pub(super) async fn head(
        &self,
        directory: &Path,
        control: &OperationControl,
    ) -> Result<Revision, Error> {
        self.verify_commit(directory, "HEAD", control)
            .await?
            .ok_or_else(|| worktree_git_err!(NotFound, "worktree has no HEAD commit"))
    }

    /// Resolves a branch tip, or `None` when the branch does not exist.
    pub(super) async fn branch_tip(
        &self,
        repository: &Path,
        branch: &BranchName,
        control: &OperationControl,
    ) -> Result<Option<Revision>, Error> {
        self.verify_commit(repository, &branch.to_ref(), control)
            .await
    }

    /// Resolves `name` to a commit, or `None` when it names none.
    pub(super) async fn verify_commit(
        &self,
        directory: &Path,
        name: &str,
        control: &OperationControl,
    ) -> Result<Option<Revision>, Error> {
        let spec = format!("{name}^{{commit}}");
        let output = self
            .git
            .run(
                directory,
                &[
                    os("rev-parse"),
                    os("--verify"),
                    os("--quiet"),
                    os("--end-of-options"),
                    os(&spec),
                ],
                control,
                Stdout::Capture(QUERY_OUTPUT_BYTES),
            )
            .await?;
        match output.status.code() {
            Some(0) => Revision::new(output.text()?)
                .map(Some)
                .map_err(invalid_output),
            Some(1) => Ok(None),
            _ => Err(worktree_git_err!(Git, "git could not resolve a revision")),
        }
    }

    /// Lists the repository's registered worktrees.
    pub(super) async fn worktrees(
        &self,
        repository: &Path,
        control: &OperationControl,
    ) -> Result<Vec<WorktreeEntry>, Error> {
        let output = self
            .git
            .run(
                repository,
                &[os("worktree"), os("list"), os("--porcelain"), os("-z")],
                control,
                Stdout::Capture(WORKTREE_LIST_BYTES),
            )
            .await?;
        if !output.status.success() {
            return Err(worktree_git_err!(Git, "git could not list worktrees"));
        }
        Ok(parse_worktree_list(&output.stdout))
    }
}

/// Compares paths after resolving symlinks in their existing prefix.
pub(super) async fn same_path(left: &Path, right: &Path) -> bool {
    left == right || comparable(left).await == comparable(right).await
}

async fn comparable(path: &Path) -> PathBuf {
    if let Ok(canonical) = tokio::fs::canonicalize(path).await {
        return canonical;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => tokio::fs::canonicalize(parent)
            .await
            .map_or_else(|_| path.to_path_buf(), |parent| parent.join(name)),
        _ => path.to_path_buf(),
    }
}

async fn canonicalize(path: &Path) -> Result<PathBuf, Error> {
    tokio::fs::canonicalize(path)
        .await
        .map_err(|error| worktree_git_err!(Io, "failed to resolve a path", error))
}

pub(super) async fn is_directory(path: &Path) -> bool {
    tokio::fs::metadata(path)
        .await
        .is_ok_and(|metadata| metadata.is_dir())
}
