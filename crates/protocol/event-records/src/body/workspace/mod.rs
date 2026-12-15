//! Workspace kinds (0x0300-0x03FF).
use crate::prelude::*;

use id_base::{AttemptId, ItemId};

use crate::{BlobRef, BoundedText, Effects, FailureClass, WorkspaceOutcome};

event_body!(
    /// `0x0301`: a command run for the user began.
    WorkspaceActionStarted {
        item_id: ItemId,
        attempt_id: AttemptId,
        summary: BoundedText<2048>,
    }
);

event_body!(
    /// `0x0302`: a command run for the user ended.
    WorkspaceActionFinished {
        item_id: ItemId,
        outcome: WorkspaceOutcome,
        failure_class: Option<FailureClass>,
        exit_code: Option<i32>,
        output: Option<BlobRef>,
        output_preview: BoundedText<4096>,
        duration_ms: u64,
        effects: Option<Effects>,
    }
);
