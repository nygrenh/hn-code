//! Workspace kinds (0x0300-0x03FF).
use crate::prelude::*;

use id_base::{AttemptId, ItemId, ProjectId};

use crate::{
    BlobRef, BoundedText, DiffSummary, Effects, FailureClass, GitRev, WorkspaceAction,
    WorkspaceOutcome,
};

event_body!(
    /// `0x0300`: the session worktree was created.
    WorkspacePrepared {
        project_id: ProjectId,
        branch: BoundedText<255>,
        base_revision: GitRev,
        attempt_id: AttemptId,
    }
);

event_body!(
    /// `0x0301`: a direct workspace action began.
    WorkspaceActionStarted {
        item_id: ItemId,
        action: WorkspaceAction,
        attempt_id: AttemptId,
        summary: BoundedText<2048>,
    }
);

event_body!(
    /// `0x0302`: a direct workspace action ended.
    WorkspaceActionFinished {
        item_id: ItemId,
        action: WorkspaceAction,
        outcome: WorkspaceOutcome,
        failure_class: Option<FailureClass>,
        exit_code: Option<i32>,
        revision_before: Option<GitRev>,
        revision_after: Option<GitRev>,
        output: Option<BlobRef>,
        output_preview: BoundedText<4096>,
        diff: Option<DiffSummary>,
        duration_ms: u64,
        effects: Option<Effects>,
    }
);
