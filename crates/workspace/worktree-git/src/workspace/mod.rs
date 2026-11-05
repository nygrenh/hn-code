use crate::prelude::*;

use crate::run_git_output;
use std::{ffi::OsString, path::Path};
use tokio::time::Instant;
use worktree::OperationControl;

mod inspection;
mod lifecycle;
mod mutations;
mod revision;

/// Bounded Git status and tracked diff, including staged and unstaged changes.
#[derive(Debug)]
pub struct WorkspaceInspection {
    status: String,
    diff: String,
    truncated: bool,
}
impl WorkspaceInspection {
    /// Reports that the tracked diff exceeded the capture bound.
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// Returns porcelain status; untracked files appear here.
    pub fn status(&self) -> &str {
        &self.status
    }
    /// Returns the tracked diff against the recorded base.
    pub fn diff(&self) -> &str {
        &self.diff
    }
}

impl GitWorktreeManager {
    pub(super) async fn workspace_git(
        &self,
        directory: &Path,
        arguments: &[&str],
        control: &OperationControl,
    ) -> Result<String, Error> {
        if control.is_cancelled() {
            return Err(worktree_git_err!(
                Cancelled,
                "git workspace operation was cancelled"
            ));
        }
        let arguments: Vec<OsString> = arguments.iter().map(OsString::from).collect();
        let output = run_git_output(
            &self.git,
            directory,
            &arguments,
            Instant::now() + control.timeout().min(self.max_timeout),
            control,
            true,
        )
        .await?;
        if !output.status.success() {
            return Err(worktree_git_err!(Git, "git workspace operation failed"));
        }
        String::from_utf8(output.stdout)
            .map_err(|error| worktree_git_err!(Git, "git workspace output is not utf-8", error))
    }
}

fn validate_revision(value: &str) -> Result<(), Error> {
    if !matches!(value.len(), 40 | 64) || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(worktree_git_err!(
            InvalidConfiguration,
            "workspace revision is invalid"
        ));
    }
    Ok(())
}
