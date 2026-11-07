//! Workspace kinds.
use crate::prelude::*;

use event_records::{self as records, BlobRef, BoundedText, DiffSummary, GitRev, WorkspaceAction};
use id_base::{AttemptId, ItemId, ProjectId};
use work_queue::{Effects, FailureClass};

use crate::{
    convert::{class_from_record, class_to_record, effects_from_record, effects_to_record},
    event::empty_ext,
};

mirror_event!(
    /// The session worktree was created.
    WorkspacePrepared {
        /// The project.
        project_id: ProjectId,
        /// The worktree branch.
        branch: BoundedText<255>,
        /// The base revision.
        base_revision: GitRev,
        /// The prepare attempt.
        attempt_id: AttemptId,
    }
);
debug_fields!(WorkspacePrepared: project_id, branch, base_revision, attempt_id);

mirror_event!(
    /// A direct workspace action began.
    WorkspaceActionStarted {
        /// The item.
        item_id: ItemId,
        /// The action.
        action: WorkspaceAction,
        /// Its attempt row, inserted in the same commit.
        attempt_id: AttemptId,
        /// A human summary.
        summary: BoundedText<2048>,
    }
);
debug_fields!(WorkspaceActionStarted: item_id, action, attempt_id);

/// How a workspace action ended; the class and effects hold only for their outcome.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkspaceActionEnd {
    /// Finished normally.
    Succeeded,
    /// Failed.
    Failed {
        /// The class.
        class: FailureClass,
    },
    /// Ended by a Stop.
    Stopped,
    /// Ended by a crash or shutdown.
    Interrupted {
        /// Whether effects may have happened.
        effects: Effects,
    },
}

/// A direct workspace action ended.
#[derive(Clone, Eq, PartialEq)]
pub struct WorkspaceActionFinished {
    /// The item.
    pub item_id: ItemId,
    /// The action.
    pub action: WorkspaceAction,
    /// How it ended.
    pub end: WorkspaceActionEnd,
    /// The exit code.
    pub exit_code: Option<i32>,
    /// The revision before.
    pub revision_before: Option<GitRev>,
    /// The revision after.
    pub revision_after: Option<GitRev>,
    /// The output blob.
    pub output: Option<BlobRef>,
    /// The output preview.
    pub output_preview: BoundedText<4096>,
    /// The diff.
    pub diff: Option<DiffSummary>,
    /// The duration.
    pub duration_ms: u64,
}

debug_fields!(WorkspaceActionFinished: item_id, action, end, exit_code, duration_ms);

impl TryFrom<records::WorkspaceActionFinished> for WorkspaceActionFinished {
    type Error = Error;

    fn try_from(body: records::WorkspaceActionFinished) -> Result<Self, Error> {
        use records::WorkspaceOutcome as Outcome;
        let invalid = |field, message| session_err!(InvalidEvent { field }, message);
        let end = match (body.outcome, body.failure_class, body.effects) {
            (Outcome::Succeeded, None, None) => WorkspaceActionEnd::Succeeded,
            (Outcome::Stopped, None, None) => WorkspaceActionEnd::Stopped,
            (Outcome::Failed, Some(class), None) => WorkspaceActionEnd::Failed {
                class: class_from_record(class)?,
            },
            (Outcome::Interrupted, None, Some(effects)) => WorkspaceActionEnd::Interrupted {
                effects: effects_from_record(effects)?,
            },
            (Outcome::Unknown(_), ..) => {
                return Err(invalid("outcome", "unknown workspace outcome"));
            }
            _ => {
                return Err(invalid(
                    "failure_class",
                    "class and effects hold only for their outcome",
                ));
            }
        };
        Ok(Self {
            item_id: body.item_id,
            action: body.action,
            end,
            exit_code: body.exit_code,
            revision_before: body.revision_before,
            revision_after: body.revision_after,
            output: body.output,
            output_preview: body.output_preview,
            diff: body.diff,
            duration_ms: body.duration_ms,
        })
    }
}

impl TryFrom<WorkspaceActionFinished> for records::WorkspaceActionFinished {
    type Error = Error;

    fn try_from(event: WorkspaceActionFinished) -> Result<Self, Error> {
        use records::WorkspaceOutcome as Outcome;
        let (outcome, failure_class, effects) = match event.end {
            WorkspaceActionEnd::Succeeded => (Outcome::Succeeded, None, None),
            WorkspaceActionEnd::Stopped => (Outcome::Stopped, None, None),
            WorkspaceActionEnd::Failed { class } => {
                (Outcome::Failed, Some(class_to_record(class)), None)
            }
            WorkspaceActionEnd::Interrupted { effects } => {
                (Outcome::Interrupted, None, Some(effects_to_record(effects)))
            }
        };
        Ok(Self {
            item_id: event.item_id,
            action: event.action,
            outcome,
            failure_class,
            exit_code: event.exit_code,
            revision_before: event.revision_before,
            revision_after: event.revision_after,
            output: event.output,
            output_preview: event.output_preview,
            diff: event.diff,
            duration_ms: event.duration_ms,
            effects,
            ext: empty_ext(),
        })
    }
}
