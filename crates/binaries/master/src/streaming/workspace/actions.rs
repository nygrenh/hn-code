use crate::prelude::*;

use super::{
    ExecutionRuntime, METADATA_LIMIT, SessionWorkspace, control, git_error, io_error, read_bounded,
    valid_revision, write_json,
};
use crate::Error;
use std::path::PathBuf;

const MAX_ACTION_RECEIPTS: usize = 1024;
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ActionReceipt {
    action: String,
    message: String,
    before: String,
    target: String,
    result: Option<String>,
}

impl ExecutionRuntime {
    pub(crate) async fn commit_workspace(
        &self,
        session_id: id_base::Id,
        request_id: id_base::Id,
        message: String,
    ) -> Result<String, Error> {
        if message.trim().is_empty() || message.len() > 4096 || message.contains('\0') {
            return Err(master_err!(Protocol, "workspace commit message is invalid"));
        }
        let workspace = Box::pin(self.session_workspace(session_id, false)).await?;
        let head = self
            .worktrees
            .current_revision(workspace.worktree.path(), control()?)
            .await
            .map_err(git_error)?;
        let (path, mut receipt) =
            action_receipt(&workspace, request_id, "commit", &message, &head, "").await?;
        if let Some(result) = receipt.result {
            return Ok(result);
        }
        let durable_message = format!("{message}\n\nTau-Request: {request_id}");
        if head != receipt.before {
            let (parents, latest_message) = self
                .worktrees
                .latest_commit(workspace.worktree.path(), control()?)
                .await
                .map_err(git_error)?;
            if parents != receipt.before || latest_message != durable_message.trim_end() {
                return Err(master_err!(
                    Lifecycle,
                    "workspace changed during an uncertain commit; inspect it before issuing another request"
                ));
            }
            receipt.result = Some(head.clone());
            write_json(&path, &receipt).await?;
            return Ok(head);
        }
        let revision = self
            .worktrees
            .commit_workspace(workspace.worktree.path(), &durable_message, control()?)
            .await
            .map_err(git_error)?;
        receipt.result = Some(revision.clone());
        write_json(&path, &receipt).await?;
        Ok(revision)
    }

    pub(crate) async fn apply_workspace(
        &self,
        session_id: id_base::Id,
        request_id: id_base::Id,
    ) -> Result<String, Error> {
        let workspace = Box::pin(self.session_workspace(session_id, false)).await?;
        let _apply_guard = tokio::time::timeout(super::TOOL_CALL_TIMEOUT, self.apply_lock.lock())
            .await
            .map_err(|error| {
                master_err!(Lifecycle, "workspace apply lock deadline expired", error)
            })?;
        let (_, common) = self
            .worktrees
            .workspace_identity(&workspace.journal.repository, control()?)
            .await
            .map_err(git_error)?;
        let _repository_lease = self
            .filesystem_lease(PathBuf::from(common).join("tau-master-apply.lock"))
            .await?;
        let target = self
            .worktrees
            .current_revision(workspace.worktree.path(), control()?)
            .await
            .map_err(git_error)?;
        let (path, mut receipt) = action_receipt(
            &workspace,
            request_id,
            "apply",
            "",
            &workspace.journal.base_revision,
            &target,
        )
        .await?;
        if let Some(result) = receipt.result {
            return Ok(result);
        }
        if receipt.target != target {
            return Err(master_err!(
                Lifecycle,
                "workspace changed during an uncertain apply"
            ));
        }
        let inspection = self
            .worktrees
            .inspect_workspace(
                workspace.worktree.path(),
                &workspace.journal.base_revision,
                control()?,
            )
            .await
            .map_err(git_error)?;
        if !inspection.status().is_empty() {
            return Err(master_err!(
                Lifecycle,
                "commit workspace changes before applying them"
            ));
        }
        let destination = self
            .worktrees
            .current_revision(&workspace.journal.repository, control()?)
            .await
            .map_err(git_error)?;
        // A hook or journal write may have failed after the fast-forward. An
        // exact target HEAD is a durable result and never reruns the mutation.
        let result = if destination == target {
            target
        } else {
            self.worktrees
                .apply_workspace(
                    &workspace.journal.repository,
                    &receipt.before,
                    &receipt.target,
                    control()?,
                )
                .await
                .map_err(git_error)?
        };
        receipt.result = Some(result.clone());
        write_json(&path, &receipt).await?;
        Ok(result)
    }
}

async fn action_receipt(
    workspace: &SessionWorkspace,
    request_id: id_base::Id,
    action: &str,
    message: &str,
    before: &str,
    target: &str,
) -> Result<(PathBuf, ActionReceipt), Error> {
    let directory = workspace.journal_path.with_extension("actions");
    tokio::fs::create_dir_all(&directory)
        .await
        .map_err(io_error)?;
    let path = directory.join(format!("{request_id}.json"));
    let receipt = match read_bounded(&path, METADATA_LIMIT).await {
        Ok(bytes) => {
            json_base::serde_json::from_slice::<ActionReceipt>(&bytes).map_err(|error| {
                master_err!(Lifecycle, "workspace action receipt is invalid", error)
            })?
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut entries = tokio::fs::read_dir(&directory).await.map_err(io_error)?;
            let mut count = 0;
            while entries.next_entry().await.map_err(io_error)?.is_some() {
                count += 1;
                if count >= MAX_ACTION_RECEIPTS {
                    return Err(master_err!(
                        Resource,
                        "workspace action receipt limit is reached"
                    ));
                }
            }
            let receipt = ActionReceipt {
                action: action.to_owned(),
                message: message.to_owned(),
                before: before.to_owned(),
                target: target.to_owned(),
                result: None,
            };
            write_json(&path, &receipt).await?;
            receipt
        }
        Err(error) => return Err(io_error(error)),
    };
    if receipt.action != action
        || receipt.message != message
        || !valid_revision(&receipt.before)
        || (action == "apply" && !valid_revision(&receipt.target))
        || receipt
            .result
            .as_deref()
            .is_some_and(|value| !valid_revision(value))
    {
        return Err(master_err!(
            Lifecycle,
            "workspace request conflicts with its durable receipt"
        ));
    }
    Ok((path, receipt))
}
