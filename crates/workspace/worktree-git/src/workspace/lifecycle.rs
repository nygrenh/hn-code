use crate::prelude::*;

use super::validate_revision;
use crate::run_git_output;
use std::ffi::OsString;
use tokio::time::Instant;
use worktree::OperationControl;

impl GitWorktreeManager {
    /// Creates a retained checkout, recovering an already-created base branch.
    ///
    /// # Errors
    /// Returns collision if a prior branch moved beyond the recorded base; no
    /// retained commit is discarded. Other Git, IO, timeout, cancellation and
    /// output-bound errors preserve partial worktree/branch state for recovery.
    /// Commands run in order with bounded deadlines and child drainage.
    /// # Panics
    /// Does not panic for validated request input.
    pub async fn recover_or_create_workspace(
        &self,
        request: worktree::WorktreeRequest,
        control: OperationControl,
    ) -> Result<worktree::Worktree, Error> {
        use worktree::WorktreeManager;
        validate_revision(request.start_point())?;
        let reference = format!("refs/heads/{}", request.branch().as_str());
        let arguments = [
            OsString::from("show-ref"),
            OsString::from("--verify"),
            OsString::from("--hash"),
            OsString::from(reference),
        ];
        let output = run_git_output(
            &self.git,
            request.repository(),
            &arguments,
            Instant::now() + control.timeout().min(self.max_timeout),
            &control,
            true,
        )
        .await?;
        if !output.status.success() {
            return self.create(request, control).await;
        }
        if String::from_utf8_lossy(&output.stdout).trim() != request.start_point() {
            return Err(worktree_git_err!(
                Collision,
                "retained branch has moved from the recorded workspace base"
            ));
        }
        let destination = request.destination().to_str().ok_or_else(|| {
            worktree_git_err!(InvalidConfiguration, "workspace path is not utf-8")
        })?;
        self.workspace_git(
            request.repository(),
            &["worktree", "add", destination, request.branch().as_str()],
            &control,
        )
        .await?;
        worktree::Worktree::new(
            request.destination().to_path_buf(),
            request.branch().clone(),
        )
        .map_err(|error| {
            worktree_git_err!(Internal, "retained workspace identity is invalid", error)
        })
    }
}
