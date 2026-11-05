use crate::prelude::*;

use super::validate_revision;
use crate::run_git_output;
use std::{ffi::OsString, path::Path};
use tokio::time::Instant;
use worktree::OperationControl;

impl GitWorktreeManager {
    /// Resolves HEAD to a full commit hash under a bounded Git deadline.
    ///
    /// # Errors
    /// Returns Git, output-bound, IO, timeout or cancellation errors; no files change.
    /// Cancellation kills and drains the child; dropping cannot confirm drainage.
    /// # Panics
    /// Does not panic for repository input.
    pub async fn current_revision(
        &self,
        directory: &Path,
        control: OperationControl,
    ) -> Result<String, Error> {
        Ok(self
            .workspace_git(directory, &["rev-parse", "--verify", "HEAD"], &control)
            .await?
            .trim()
            .to_owned())
    }
    /// Verifies the branch and common Git directory of a retained worktree.
    ///
    /// # Errors
    /// Returns Git, IO, output-bound, timeout or cancellation errors; no files change.
    /// Commands run in order with individual bounded deadlines and drained children.
    /// # Panics
    /// Does not panic for repository input.
    pub async fn workspace_identity(
        &self,
        directory: &Path,
        control: OperationControl,
    ) -> Result<(String, String), Error> {
        let branch = self
            .workspace_git(directory, &["symbolic-ref", "--short", "HEAD"], &control)
            .await?;
        let common = self
            .workspace_git(
                directory,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
                &control,
            )
            .await?;
        Ok((branch.trim().to_owned(), common.trim().to_owned()))
    }
    /// Reads the latest commit's parent hashes and message for durable recovery.
    ///
    /// # Errors
    /// Returns Git, IO, output-bound, timeout or cancellation errors; read-only.
    /// Children are bounded and drained; dropping cannot confirm drainage.
    /// # Panics
    /// Does not panic for repository input.
    pub async fn latest_commit(
        &self,
        directory: &Path,
        control: OperationControl,
    ) -> Result<(String, String), Error> {
        let parents = self
            .workspace_git(directory, &["log", "-1", "--format=%P"], &control)
            .await?;
        let message = self
            .workspace_git(directory, &["log", "-1", "--format=%B"], &control)
            .await?;
        Ok((parents.trim().to_owned(), message.trim_end().to_owned()))
    }
    /// Resolves an arbitrary non-option Git revision to a full commit hash.
    ///
    /// # Errors
    /// Returns invalid-configuration for empty, oversized, control-bearing or
    /// option-like refs; Git, IO, timeout, output-bound or cancellation errors
    /// otherwise. Read-only, with bounded child termination and drainage.
    /// # Panics
    /// Does not panic for arbitrary revision text.
    pub async fn resolve_revision(
        &self,
        repository: &Path,
        revision: &str,
        control: OperationControl,
    ) -> Result<String, Error> {
        if revision.is_empty()
            || revision.len() > 256
            || revision.starts_with('-')
            || revision.bytes().any(|byte| byte.is_ascii_control())
        {
            return Err(worktree_git_err!(
                InvalidConfiguration,
                "workspace revision request is invalid"
            ));
        }
        let commit = format!("{revision}^{{commit}}");
        let value = self
            .workspace_git(
                repository,
                &["rev-parse", "--verify", "--end-of-options", &commit],
                &control,
            )
            .await?
            .trim()
            .to_owned();
        validate_revision(&value)?;
        Ok(value)
    }
    /// Tests whether a full retained revision is reachable from destination HEAD.
    ///
    /// # Errors
    /// Returns invalid-configuration, Git, IO, timeout, output-bound or cancellation
    /// errors. Read-only and individually bounded; started children are drained.
    /// # Panics
    /// Does not panic for arbitrary revision text.
    pub async fn is_revision_applied(
        &self,
        repository: &Path,
        revision: &str,
        control: OperationControl,
    ) -> Result<bool, Error> {
        validate_revision(revision)?;
        let arguments = [
            OsString::from("merge-base"),
            OsString::from("--is-ancestor"),
            OsString::from(revision),
            OsString::from("HEAD"),
        ];
        let output = run_git_output(
            &self.git,
            repository,
            &arguments,
            Instant::now() + control.timeout().min(self.max_timeout),
            &control,
            true,
        )
        .await?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(worktree_git_err!(Git, "workspace ancestry check failed")),
        }
    }
}
