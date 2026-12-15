//! Workspace kinds.
use crate::prelude::*;

use event_records::{self as records, BlobRef, BoundedText};
use id_base::{AttemptId, ItemId};
use work_queue::{Effects, FailureClass};

use crate::{
    convert::{class_from_record, class_to_record, effects_from_record, effects_to_record},
    event::empty_ext,
};

mirror_event!(
    /// A command run for the user began.
    WorkspaceActionStarted {
        /// The item.
        item_id: ItemId,
        /// Its attempt row, inserted in the same commit.
        attempt_id: AttemptId,
        /// A human summary.
        summary: BoundedText<2048>,
    }
);
debug_fields!(WorkspaceActionStarted: item_id, attempt_id);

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

/// A command run for the user ended.
#[derive(Clone, Eq, PartialEq)]
pub struct WorkspaceActionFinished {
    /// The item.
    pub item_id: ItemId,
    /// How it ended.
    pub end: WorkspaceActionEnd,
    /// The exit code.
    pub exit_code: Option<i32>,
    /// The output blob.
    pub output: Option<BlobRef>,
    /// The output preview.
    pub output_preview: BoundedText<4096>,
    /// The duration.
    pub duration_ms: u64,
}

debug_fields!(WorkspaceActionFinished: item_id, end, exit_code, duration_ms);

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
            end,
            exit_code: body.exit_code,
            output: body.output,
            output_preview: body.output_preview,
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
            outcome,
            failure_class,
            exit_code: event.exit_code,
            output: event.output,
            output_preview: event.output_preview,
            duration_ms: event.duration_ms,
            effects,
            ext: empty_ext(),
        })
    }
}
