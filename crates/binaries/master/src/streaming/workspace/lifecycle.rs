use crate::prelude::*;

use super::*;

impl ExecutionRuntime {
    /// Retention is explicit: no successful tool, cancellation, turn completion,
    /// or restart removes this checkout. A clean unchanged checkout can be
    /// released by `cleanup_workspace`; modified or committed work is retained.
    pub(super) async fn session_workspace(
        &self,
        session_id: id_base::Id,
        create: bool,
    ) -> Result<SessionWorkspace, Error> {
        self.session_workspace_controlled(session_id, create, control()?)
            .await
    }

    pub(super) async fn session_workspace_controlled(
        &self,
        session_id: id_base::Id,
        create: bool,
        operation: OperationControl,
    ) -> Result<SessionWorkspace, Error> {
        self.session_workspace_at_base(session_id, create, operation, None)
            .await
    }

    async fn session_workspace_at_base(
        &self,
        session_id: id_base::Id,
        create: bool,
        operation: OperationControl,
        requested_base: Option<String>,
    ) -> Result<SessionWorkspace, Error> {
        if operation.is_cancelled() {
            return Err(master_err!(Model, "model tool execution was cancelled"));
        }
        let guard = self.lock_workspace(session_id, &operation).await?;
        let repository = tokio::fs::canonicalize(&self.repository)
            .await
            .map_err(io_error)?;
        let namespace = self.worktree_root.join(self.workspace.as_str());
        if create {
            tokio::fs::create_dir_all(&namespace)
                .await
                .map_err(io_error)?;
        }
        let root = tokio::fs::canonicalize(&namespace)
            .await
            .map_err(io_error)?;
        let session = session_id.to_string();
        let path = root.join(format!("session-{session}"));
        let journal_path = root.join(format!("session-{session}.json"));
        let file_lease = self
            .filesystem_lease(root.join(format!("session-{session}.lock")))
            .await?;
        let branch = format!("tau/session/{}/{session}", self.workspace.as_str());
        let journal = match read_journal(&journal_path).await {
            Ok(journal) => journal,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && create => {
                let mut entries = tokio::fs::read_dir(&root).await.map_err(io_error)?;
                let mut retained = 0;
                while let Some(entry) = entries.next_entry().await.map_err(io_error)? {
                    if entry.file_name().to_string_lossy().ends_with(".json")
                        && !read_journal(&entry.path()).await.map_err(io_error)?.cleaned
                    {
                        retained += 1;
                    }
                    if retained >= MAX_RETAINED_WORKSPACES {
                        return Err(master_err!(
                            Resource,
                            "retained workspace limit is reached; clean up unchanged sessions explicitly"
                        ));
                    }
                }
                let base_revision = if let Some(base) = requested_base.as_ref() {
                    base.clone()
                } else {
                    self.worktrees
                        .current_revision(&repository, operation.clone())
                        .await
                        .map_err(git_error)?
                };
                let journal = Journal {
                    version: 1,
                    session: session.clone(),
                    repository: repository.clone(),
                    path: path.clone(),
                    branch: branch.clone(),
                    base_revision,
                    cleaned: false,
                };
                // Write intent first. A failed Git creation remains recoverable;
                // an existing checkout is validated before it is adopted.
                write_json(&journal_path, &journal).await?;
                journal
            }
            Err(error) => return Err(io_error(error)),
        };
        if journal.version != 1
            || journal.session != session
            || journal.repository != repository
            || journal.path != path
            || journal.branch != branch
            || !valid_revision(&journal.base_revision)
        {
            return Err(master_err!(
                Lifecycle,
                "retained workspace metadata is invalid"
            ));
        }
        if requested_base
            .as_ref()
            .is_some_and(|base| base != &journal.base_revision)
        {
            return Err(master_err!(
                Lifecycle,
                "requested revision conflicts with the session workspace base"
            ));
        }
        if journal.cleaned {
            return Err(master_err!(
                Unavailable,
                "session workspace was explicitly cleaned up"
            ));
        }
        let branch = BranchName::new(branch)
            .map_err(|error| master_err!(Lifecycle, "workspace branch is invalid", error))?;
        let worktree = if tokio::fs::try_exists(&path).await.map_err(io_error)? {
            if tokio::fs::canonicalize(&path).await.map_err(io_error)? != path {
                return Err(master_err!(
                    Lifecycle,
                    "retained workspace path is not canonical"
                ));
            }
            Worktree::new(path.clone(), branch).map_err(|error| {
                master_err!(Lifecycle, "retained workspace identity is invalid", error)
            })?
        } else if create {
            let request = WorktreeRequest::new(&repository, &path, branch, &journal.base_revision)
                .map_err(|error| master_err!(Lifecycle, "workspace request is invalid", error))?;
            self.worktrees
                .recover_or_create_workspace(request, operation.clone())
                .await
                .map_err(git_error)?
        } else {
            return Err(master_err!(
                Unavailable,
                "session workspace is not available"
            ));
        };
        let (actual_branch, actual_common) = self
            .worktrees
            .workspace_identity(&path, operation.clone())
            .await
            .map_err(git_error)?;
        let (_, repository_common) = self
            .worktrees
            .workspace_identity(&repository, operation.clone())
            .await
            .map_err(git_error)?;
        if actual_branch != journal.branch
            || tokio::fs::canonicalize(actual_common)
                .await
                .map_err(io_error)?
                != tokio::fs::canonicalize(repository_common)
                    .await
                    .map_err(io_error)?
        {
            return Err(master_err!(
                Lifecycle,
                "retained workspace git identity changed"
            ));
        }
        Ok(SessionWorkspace {
            journal,
            journal_path,
            worktree,
            _guard: guard,
            _file_lease: file_lease,
        })
    }
    pub(crate) async fn validate_session_revision(
        &self,
        session_id: id_base::Id,
        requested_revision: &str,
    ) -> Result<(), Error> {
        let revision = self
            .worktrees
            .resolve_revision(&self.repository, requested_revision, control()?)
            .await
            .map_err(git_error)?;
        let _workspace = self
            .session_workspace_at_base(session_id, true, control()?, Some(revision))
            .await?;
        Ok(())
    }
}
