use crate::prelude::*;

use super::{WorkspaceInspection, validate_revision};
use crate::{OutputPolicy, run_git_output_policy};
use std::{ffi::OsString, path::Path};
use tokio::time::Instant;
use worktree::OperationControl;

impl GitWorktreeManager {
    /// Inspects status and tracked changes against a validated full base hash.
    ///
    /// # Errors
    /// Returns invalid-configuration, Git, IO, output-bound, timeout or cancellation
    /// errors. Each command is bounded; no files change or tasks detach.
    /// # Panics
    /// Does not panic for arbitrary base text.
    pub async fn inspect_workspace(
        &self,
        directory: &Path,
        base: &str,
        control: OperationControl,
    ) -> Result<WorkspaceInspection, Error> {
        validate_revision(base)?;
        let status = self
            .workspace_git(
                directory,
                &["status", "--porcelain=v1", "--untracked-files=all"],
                &control,
            )
            .await?;
        let arguments = ["diff", "--no-ext-diff", "--no-textconv", base, "--"].map(OsString::from);
        let output = run_git_output_policy(
            &self.git,
            directory,
            &arguments,
            Instant::now() + control.timeout().min(self.max_timeout),
            &control,
            true,
            OutputPolicy::Truncate,
        )
        .await?;
        if !output.status.success() {
            return Err(worktree_git_err!(Git, "git workspace diff failed"));
        }
        // Only the final multibyte codepoint can be cut by the byte bound.
        let diff = String::from_utf8_lossy(&output.stdout).into_owned();
        let truncated = output.truncated;
        Ok(WorkspaceInspection {
            status,
            diff,
            truncated,
        })
    }
}
