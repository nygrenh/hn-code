use crate::prelude::*;

use super::validate_revision;
use std::path::Path;
use worktree::OperationControl;

impl GitWorktreeManager {
    /// Stages all workspace changes and creates a commit with normal Git hooks.
    ///
    /// # Errors
    /// Returns invalid-configuration, Git, IO, output-bound, timeout or cancellation
    /// errors. A failure may leave staged changes or a created commit. Files are
    /// preserved. Commands run in order, each under a deadline with child drainage.
    /// # Panics
    /// Does not panic for arbitrary commit messages.
    pub async fn commit_workspace(
        &self,
        directory: &Path,
        message: &str,
        control: OperationControl,
    ) -> Result<String, Error> {
        if message.trim().is_empty() || message.len() > 4096 || message.contains('\0') {
            return Err(worktree_git_err!(
                InvalidConfiguration,
                "workspace commit message is invalid"
            ));
        }
        self.workspace_git(directory, &["add", "--all", "--", "."], &control)
            .await?;
        self.workspace_git(directory, &["commit", "-m", message], &control)
            .await?;
        self.current_revision(directory, control).await
    }
    /// Applies a retained revision as a fast-forward with normal Git hooks.
    ///
    /// # Errors
    /// Returns Dirty unless the destination is clean and still at the recorded
    /// base; otherwise returns invalid-configuration, Git, IO, output-bound,
    /// timeout or cancellation errors. A failed hook may follow a successful
    /// fast-forward; inspect HEAD before retrying. Files are never reset or forced.
    /// Commands run in order, individually bounded and drained; external Git
    /// writers must not mutate the destination concurrently.
    /// # Panics
    /// Does not panic for arbitrary revision text.
    pub async fn apply_workspace(
        &self,
        repository: &Path,
        base: &str,
        revision: &str,
        control: OperationControl,
    ) -> Result<String, Error> {
        validate_revision(base)?;
        validate_revision(revision)?;
        let status = self
            .workspace_git(
                repository,
                &["status", "--porcelain=v1", "--untracked-files=all"],
                &control,
            )
            .await?;
        if !status.is_empty() || self.current_revision(repository, control.clone()).await? != base {
            return Err(worktree_git_err!(
                Dirty,
                "repository has changes or has moved from the workspace base"
            ));
        }
        self.workspace_git(
            repository,
            &[
                "merge",
                "--ff-only",
                "--no-edit",
                "--no-overwrite-ignore",
                revision,
            ],
            &control,
        )
        .await?;
        self.current_revision(repository, control).await
    }
}
