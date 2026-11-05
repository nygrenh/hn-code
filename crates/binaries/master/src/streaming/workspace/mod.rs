use crate::prelude::*;

use super::{ExecutionRuntime, TOOL_CALL_TIMEOUT};
use crate::Error;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    sync::{Mutex, OwnedMutexGuard},
};
use worktree::{BranchName, OperationControl, Worktree, WorktreeManager, WorktreeRequest};

use journal::{read_bounded, read_journal, write_json};

mod actions;
mod artifact;
mod execution;
mod journal;
mod lifecycle;
mod locks;

const METADATA_LIMIT: usize = 16 * 1024;
const MAX_RETAINED_WORKSPACES: usize = 256;
const MAX_ACTIVE_WORKSPACES: usize = 1024;
const INSPECTION_TEXT_LIMIT: usize = 16 * 1024;

#[derive(Debug)]
pub(crate) struct WorkspaceInspection {
    pub(crate) base_revision: String,
    pub(crate) head_revision: String,
    pub(crate) branch: String,
    pub(crate) path: String,
    pub(crate) status: String,
    pub(crate) diff: String,
    pub(crate) truncated: bool,
}

/// Private durable representation, validated before it becomes workspace state.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: u32,
    session: String,
    repository: PathBuf,
    path: PathBuf,
    branch: String,
    base_revision: String,
    #[serde(default)]
    cleaned: bool,
}
struct SessionWorkspace {
    journal: Journal,
    journal_path: PathBuf,
    worktree: Worktree,
    _guard: OwnedMutexGuard<()>,
    _file_lease: std::fs::File,
}

impl ExecutionRuntime {
    pub(crate) async fn prepare_workspace(&self, session_id: id_base::Id) -> Result<(), Error> {
        let _workspace = Box::pin(self.session_workspace(session_id, true)).await?;
        Ok(())
    }

    pub(crate) async fn inspect_workspace(
        &self,
        session_id: id_base::Id,
    ) -> Result<WorkspaceInspection, Error> {
        let workspace = Box::pin(self.session_workspace(session_id, false)).await?;
        let inspection = self
            .worktrees
            .inspect_workspace(
                workspace.worktree.path(),
                &workspace.journal.base_revision,
                control()?,
            )
            .await
            .map_err(git_error)?;
        let head_revision = self
            .worktrees
            .current_revision(workspace.worktree.path(), control()?)
            .await
            .map_err(git_error)?;
        let (status, status_truncated) =
            bounded_wire_text(inspection.status().to_owned(), INSPECTION_TEXT_LIMIT);
        let (diff, diff_truncated) =
            bounded_wire_text(inspection.diff().to_owned(), INSPECTION_TEXT_LIMIT);
        Ok(WorkspaceInspection {
            base_revision: workspace.journal.base_revision,
            head_revision,
            branch: workspace.journal.branch,
            path: workspace.journal.path.to_string_lossy().into_owned(),
            status,
            diff,
            truncated: status_truncated || diff_truncated || inspection.truncated(),
        })
    }

    pub(crate) async fn cleanup_workspace(&self, session_id: id_base::Id) -> Result<(), Error> {
        let mut workspace = Box::pin(self.session_workspace(session_id, false)).await?;
        let head = self
            .worktrees
            .current_revision(workspace.worktree.path(), control()?)
            .await
            .map_err(git_error)?;
        if head != workspace.journal.base_revision
            && !self
                .worktrees
                .is_revision_applied(&workspace.journal.repository, &head, control()?)
                .await
                .map_err(git_error)?
        {
            return Err(master_err!(
                Lifecycle,
                "workspace contains unapplied retained commits"
            ));
        }
        self.worktrees
            .remove(
                &workspace.journal.repository,
                &workspace.worktree,
                control()?,
            )
            .await
            .map_err(git_error)?;
        // Keep a tombstone so old session calls cannot silently start over.
        workspace.journal.cleaned = true;
        write_json(&workspace.journal_path, &workspace.journal).await
    }
}

fn valid_revision(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
fn control() -> Result<OperationControl, Error> {
    OperationControl::new(Duration::from_secs(30))
        .map_err(|error| master_err!(Lifecycle, "workspace deadline is invalid", error))
}
fn git_error(error: worktree_git::Error) -> Error {
    master_err!(Service, "workspace git operation failed", error)
}
fn io_error(error: std::io::Error) -> Error {
    master_err!(Service, "workspace journal operation failed", error)
}
fn bounded_text(mut text: String, limit: usize) -> (String, bool) {
    let truncated = text.len() > limit;
    if truncated {
        let mut end = limit;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    (text, truncated)
}

/// Bounds the JSON representation as well as the UTF-8 byte count. Control
/// characters can otherwise expand sixfold inside the encrypted wire envelope.
fn bounded_wire_text(mut text: String, limit: usize) -> (String, bool) {
    let mut encoded = 0;
    let mut end = text.len();
    for (index, character) in text.char_indices() {
        let length = match character {
            '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
            character if character <= '\u{1f}' => 6,
            character => character.len_utf8(),
        };
        if encoded + length > limit {
            end = index;
            break;
        }
        encoded += length;
    }
    let truncated = end < text.len();
    text.truncate(end);
    (text, truncated)
}
