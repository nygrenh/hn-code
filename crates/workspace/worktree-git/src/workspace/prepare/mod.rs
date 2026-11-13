//! Idempotent creation or re-attachment of a session worktree.
use crate::prelude::*;

use super::query::{is_directory, same_path};
use crate::git::os;
use std::path::Path;
use worktree::{OperationControl, PrepareOutcome, PrepareRequest, PreparedWorkspace};

impl GitWorkspace {
    pub(super) async fn prepare_worktree(
        &self,
        request: &PrepareRequest,
        control: &OperationControl,
    ) -> Result<PreparedWorkspace, Error> {
        let repository = request.repository().as_path();
        let path = request.worktree().as_path();
        let branch = request.branch();
        self.require_repository(repository, control).await?;
        if self
            .verify_commit(repository, request.base().as_str(), control)
            .await?
            .is_none()
        {
            return Err(worktree_git_err!(NotFound, "base commit does not exist"));
        }
        let branch_ref = branch.to_ref();
        let mut here = None;
        let mut prune = false;
        for entry in self.worktrees(repository, control).await? {
            if same_path(&entry.path, path).await {
                here = Some(entry);
            } else if entry.branch.as_deref() == Some(branch_ref.as_str()) {
                if !entry.prunable {
                    return Err(worktree_git_err!(
                        Collision,
                        "branch is checked out in another worktree"
                    ));
                }
                prune = true;
            }
        }
        if let Some(entry) = here {
            if entry.branch.as_deref() != Some(branch_ref.as_str()) {
                return Err(worktree_git_err!(
                    Collision,
                    "worktree path holds another checkout"
                ));
            }
            let present = is_directory(path).await;
            if present && !entry.locked && !entry.prunable {
                let head = self.head(path, control).await?;
                return Ok(PreparedWorkspace::new(
                    request.worktree().clone(),
                    branch.clone(),
                    request.base().clone(),
                    head,
                    PrepareOutcome::Existing,
                ));
            }
            // A half-created (locked) or stale registration: drop it, keep the branch.
            if present {
                self.git
                    .ok(
                        repository,
                        &[
                            os("worktree"),
                            os("remove"),
                            os("--force"),
                            os("--force"),
                            path.as_os_str(),
                        ],
                        control,
                    )
                    .await?;
            } else {
                prune = true;
            }
        }
        if prune {
            self.git
                .ok(repository, &[os("worktree"), os("prune")], control)
                .await?;
        }
        clear_leftover(path).await?;
        let outcome = if self
            .branch_tip(repository, branch, control)
            .await?
            .is_some()
        {
            self.git
                .ok(
                    repository,
                    &[
                        os("worktree"),
                        os("add"),
                        os("--quiet"),
                        path.as_os_str(),
                        os(branch.as_str()),
                    ],
                    control,
                )
                .await?;
            PrepareOutcome::Reattached
        } else {
            self.git
                .ok(
                    repository,
                    &[
                        os("worktree"),
                        os("add"),
                        os("--quiet"),
                        os("-b"),
                        os(branch.as_str()),
                        path.as_os_str(),
                        os(request.base().as_str()),
                    ],
                    control,
                )
                .await?;
            PrepareOutcome::Created
        };
        let head = self.head(path, control).await?;
        Ok(PreparedWorkspace::new(
            request.worktree().clone(),
            branch.clone(),
            request.base().clone(),
            head,
            outcome,
        ))
    }
}

/// Removes an empty unregistered directory at `path`; anything else collides.
async fn clear_leftover(path: &Path) -> Result<(), Error> {
    let metadata = match tokio::fs::symlink_metadata(path).await {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(worktree_git_err!(
                Io,
                "failed to inspect the worktree path",
                error
            ));
        }
    };
    let empty = metadata.is_dir()
        && tokio::fs::read_dir(path)
            .await
            .map_err(|error| worktree_git_err!(Io, "failed to read the worktree path", error))?
            .next_entry()
            .await
            .map_err(|error| worktree_git_err!(Io, "failed to read the worktree path", error))?
            .is_none();
    if !empty {
        return Err(worktree_git_err!(Collision, "worktree path is occupied"));
    }
    tokio::fs::remove_dir(path)
        .await
        .map_err(|error| worktree_git_err!(Io, "failed to clear the worktree path", error))
}
