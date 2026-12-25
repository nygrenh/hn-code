//! Core-derived session status and its precedence (S3-1 §2.3).
use crate::prelude::*;

use id_base::{ApprovalId, SummaryChoiceId};
use time_base::Timestamp;
use work_queue::{
    FailureClass, ItemKind, ItemState, LaneKind, QueueChangeKind, QueueMutation, WorkQueue,
};

text_enum!(
    /// `session_state.error_reason`.
    ErrorReason, "error_reason" {
        /// The last turn- or workspace-lane item failed; refusals and summaries do not count.
        Failed = "failed",
        /// The last turn- or workspace-lane item was interrupted.
        Interrupted = "interrupted",
    }
);

/// The status the session list shows.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SessionStatus {
    /// Nothing to do.
    Idle,
    /// Items wait in a lane.
    Queued,
    /// An item executes.
    Running,
    /// A turn waits for an approval.
    AwaitingApproval,
    /// A queued item waits for a user to choose which model writes a summary.
    AwaitingChoice,
    /// The last item ended badly and nothing was enqueued since.
    Error(ErrorReason),
}

impl SessionStatus {
    /// Returns the frozen `session_state.status` text.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Queued => "queued",
            Self::Running => "running",
            Self::AwaitingApproval => "awaiting_approval",
            Self::AwaitingChoice => "awaiting_choice",
            Self::Error(_) => "error",
        }
    }

    /// Returns the `session_state.error_reason` value.
    pub const fn error_reason(self) -> Option<ErrorReason> {
        match self {
            Self::Error(reason) => Some(reason),
            _ => None,
        }
    }
}

/// What status derivation reads.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StatusInputs {
    /// A pending approval exists.
    pub pending_approval: bool,
    /// A question about the writer of a summary is open.
    pub pending_choice: bool,
    /// An item is Running or Stopping in the turn, workspace or background lanes.
    pub executing: bool,
    /// A non-control item is Queued.
    pub queued: bool,
    /// The last terminal turn- or workspace-lane item failed, with nothing enqueued since.
    pub error: Option<ErrorReason>,
}

impl StatusInputs {
    /// Reads the queue's part.
    pub fn from_queue(
        queue: &WorkQueue,
        pending_approval: Option<ApprovalId>,
        pending_choice: Option<SummaryChoiceId>,
        error: Option<ErrorReason>,
    ) -> Self {
        let counted = |lane: LaneKind| {
            matches!(
                lane,
                LaneKind::Turn | LaneKind::Workspace | LaneKind::Background
            )
        };
        Self {
            pending_approval: pending_approval.is_some(),
            pending_choice: pending_choice.is_some(),
            executing: queue
                .items()
                .any(|item| item.state().is_executing() && counted(item.lane().kind())),
            queued: queue.items().any(|item| {
                item.state() == &ItemState::Queued && item.lane().kind() != LaneKind::Control
            }),
            error,
        }
    }
}

/// Derives the status, top rule first: approval, choice, running, queued, error, idle.
pub const fn derive_status(inputs: StatusInputs) -> SessionStatus {
    if inputs.pending_approval {
        SessionStatus::AwaitingApproval
    } else if inputs.pending_choice {
        SessionStatus::AwaitingChoice
    } else if inputs.executing {
        SessionStatus::Running
    } else if inputs.queued {
        SessionStatus::Queued
    } else if let Some(reason) = inputs.error {
        SessionStatus::Error(reason)
    } else {
        SessionStatus::Idle
    }
}

/// Returns the error mark after a committed queue change.
pub(crate) fn next_error_mark(
    mark: Option<ErrorReason>,
    mutation: &QueueMutation,
) -> Option<ErrorReason> {
    let item = mutation.item();
    if item.lane().kind() == LaneKind::Control {
        return mark;
    }
    if mutation.change() == QueueChangeKind::Enqueued {
        return None;
    }
    if !item.state().is_terminal()
        || !matches!(item.lane().kind(), LaneKind::Turn | LaneKind::Workspace)
    {
        return mark;
    }
    error_of(item.kind(), item.state())
}

/// Recomputes the mark from rows, for a projection rebuild.
///
/// `last_terminal` is the newest terminal turn- or workspace-lane item; a later
/// `latest_submitted` means something was enqueued after it.
pub fn error_mark_from_rows(
    last_terminal: Option<(ItemKind, &ItemState, Timestamp)>,
    latest_submitted: Option<Timestamp>,
) -> Option<ErrorReason> {
    let (kind, state, finished_at) = last_terminal?;
    if latest_submitted.is_some_and(|submitted| submitted > finished_at) {
        return None;
    }
    error_of(kind, state)
}

fn error_of(kind: ItemKind, state: &ItemState) -> Option<ErrorReason> {
    match state {
        // A refused change did no work, so nothing about the session is broken.
        ItemState::Failed {
            class: FailureClass::Rejected,
            ..
        } => None,
        // Without its summary the conversation goes on as before.
        ItemState::Failed { .. } if kind == ItemKind::Summarise => None,
        ItemState::Failed { .. } => Some(ErrorReason::Failed),
        ItemState::Interrupted { .. } => Some(ErrorReason::Interrupted),
        _ => None,
    }
}
