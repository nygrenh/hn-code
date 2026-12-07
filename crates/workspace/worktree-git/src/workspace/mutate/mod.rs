//! Commit, apply and remove.
use crate::prelude::*;

use super::query::{is_directory, same_path};
use crate::git::{QUERY_OUTPUT_BYTES, Stdout, os};
use worktree::{
    ApplyOutcome, ApplyRequest, CommitMessage, CommitOutcome, OperationControl, RemoveOutcome,
    RemoveRequest, WorktreePath,
};

impl GitWorkspace {
    pub(super) async fn commit_worktree(
        &self,
        worktree: &WorktreePath,
        message: &CommitMessage,
        control: &OperationControl,
    ) -> Result<CommitOutcome, Error> {
        let path = worktree.as_path();
        self.require_worktree(path).await?;
        self.git
            .ok(path, &[os("add"), os("--all")], control)
            .await?;
        let staged = !self
            .git
            .test(path, &[os("diff"), os("--cached"), os("--quiet")], control)
            .await?;
        if !staged {
            return Ok(CommitOutcome::NothingToCommit(
                self.head(path, control).await?,
            ));
        }
        self.git
            .ok(
                path,
                &[
                    os("commit"),
                    os("--quiet"),
                    os("--message"),
                    os(message.as_str()),
                ],
                control,
            )
            .await?;
        Ok(CommitOutcome::Committed(self.head(path, control).await?))
    }

    pub(super) async fn apply_revision(
        &self,
        request: &ApplyRequest,
        control: &OperationControl,
    ) -> Result<ApplyOutcome, Error> {
        let repository = request.repository().as_path();
        let revision = request.revision();
        let target = request.target();
        self.require_repository(repository, control).await?;
        if self
            .verify_commit(repository, revision.as_str(), control)
            .await?
            .is_none()
        {
            return Err(worktree_git_err!(NotFound, "revision does not exist"));
        }
        let Some(from) = self.branch_tip(repository, target, control).await? else {
            return Err(worktree_git_err!(NotFound, "target branch does not exist"));
        };
        if self
            .is_ancestor(repository, revision.as_str(), from.as_str(), control)
            .await?
        {
            return Ok(ApplyOutcome::AlreadyApplied { head: from });
        }
        if !self
            .is_ancestor(repository, from.as_str(), revision.as_str(), control)
            .await?
        {
            return Err(worktree_git_err!(
                NotFastForward,
                "target branch has diverged from the revision"
            ));
        }
        let target_ref = target.to_ref();
        let checkout = self
            .worktrees(repository, control)
            .await?
            .into_iter()
            .find(|entry| !entry.prunable && entry.branch.as_deref() == Some(target_ref.as_str()));
        if let Some(checkout) = checkout {
            let status = self
                .git
                .run(
                    &checkout.path,
                    &[
                        os("status"),
                        os("--porcelain=v1"),
                        os("--untracked-files=no"),
                    ],
                    control,
                    Stdout::Truncate(QUERY_OUTPUT_BYTES),
                )
                .await?;
            if !status.status.success() {
                return Err(worktree_git_err!(Git, "git status failed"));
            }
            if !status.stdout.is_empty() {
                return Err(worktree_git_err!(Dirty, "target checkout has changes"));
            }
            self.git
                .ok(
                    &checkout.path,
                    &[
                        os("merge"),
                        os("--ff-only"),
                        os("--no-edit"),
                        os("--quiet"),
                        os(revision.as_str()),
                    ],
                    control,
                )
                .await?;
        } else {
            self.git
                .ok(
                    repository,
                    &[
                        os("update-ref"),
                        os("-m"),
                        os("hn-code: apply workspace"),
                        os(&target_ref),
                        os(revision.as_str()),
                        os(from.as_str()),
                    ],
                    control,
                )
                .await?;
        }
        Ok(ApplyOutcome::FastForwarded {
            from,
            to: revision.clone(),
        })
    }

    pub(super) async fn remove_worktree(
        &self,
        request: &RemoveRequest,
        control: &OperationControl,
    ) -> Result<RemoveOutcome, Error> {
        let repository = request.repository().as_path();
        let path = request.worktree().as_path();
        self.require_repository(repository, control).await?;
        let mut outcome = RemoveOutcome::default();
        for entry in self.worktrees(repository, control).await? {
            if !same_path(&entry.path, path).await {
                continue;
            }
            outcome.worktree_removed = true;
            if is_directory(&entry.path).await {
                self.git
                    .ok(
                        repository,
                        &[
                            os("worktree"),
                            os("remove"),
                            os("--force"),
                            os("--force"),
                            entry.path.as_os_str(),
                        ],
                        control,
                    )
                    .await?;
            }
        }
        // Prune before the branch: git refuses to delete a branch a stale worktree holds.
        self.git
            .ok(repository, &[os("worktree"), os("prune")], control)
            .await?;
        let branch = request.branch();
        if self
            .branch_tip(repository, branch, control)
            .await?
            .is_some()
        {
            self.git
                .ok(
                    repository,
                    &[
                        os("branch"),
                        os("--delete"),
                        os("--force"),
                        os("--end-of-options"),
                        os(branch.as_str()),
                    ],
                    control,
                )
                .await?;
            outcome.branch_deleted = true;
        }
        Ok(outcome)
    }

    async fn is_ancestor(
        &self,
        repository: &std::path::Path,
        ancestor: &str,
        descendant: &str,
        control: &OperationControl,
    ) -> Result<bool, Error> {
        self.git
            .test(
                repository,
                &[
                    os("merge-base"),
                    os("--is-ancestor"),
                    os(ancestor),
                    os(descendant),
                ],
                control,
            )
            .await
    }
}
