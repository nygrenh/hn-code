//! Labels for connection, conversation and action state.
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{
    ApprovalOutcome, ApprovalState, DeviceKind, ItemState, MasterPhase, Mode, SessionStatus,
    ToolEffect, ToolStatus, TurnPhase, WorkStatus, WorkspaceAction, WorkspaceOutcome,
};

/// Conversation status in session lists.
pub const fn session_status(status: SessionStatus) -> Wording {
    Wording::label(match status {
        SessionStatus::Idle => "Idle",
        SessionStatus::Queued => "Queued",
        SessionStatus::Running => "Working",
        SessionStatus::AwaitingApproval => "Waiting for approval",
        SessionStatus::Error => "Needs attention",
        SessionStatus::Unknown(_) => "Unknown session status",
    })
}

/// Status of a queued or completed action.
pub const fn item_state(state: ItemState) -> Wording {
    Wording::label(match state {
        ItemState::Queued => "Queued",
        ItemState::Running => "Running",
        ItemState::Stopping => "Stopping",
        ItemState::Succeeded => "Succeeded",
        ItemState::Failed => "Failed",
        ItemState::Stopped => "Stopped",
        ItemState::Interrupted => "Interrupted",
        ItemState::Cancelled => "Cancelled",
        ItemState::Delivered => "Delivered",
        ItemState::Unknown(_) => "Unknown status",
    })
}

/// The current phase of a response.
pub const fn turn_phase(phase: TurnPhase) -> Wording {
    Wording::label(match phase {
        TurnPhase::WaitingForModel => "Waiting for the model",
        TurnPhase::Streaming => "Writing a response",
        TurnPhase::RunningTool => "Using a tool",
        TurnPhase::AwaitingApproval => "Waiting for approval",
        TurnPhase::WaitingForWorkspace => "Waiting for the workspace",
        TurnPhase::WaitingForResource => "Waiting for a shared resource",
        TurnPhase::Stopping => "Stopping",
        TurnPhase::Unknown(_) => "Working",
    })
}

/// Live response wording. The shell supplies the formatted observation time
/// so it can apply its own clock and timezone policy.
pub fn work_status(work: WorkStatus, observed: &str) -> Wording {
    let label = if work.waiting_on.is_some() {
        turn_phase(TurnPhase::AwaitingApproval)
    } else {
        work.phase
            .map_or_else(|| Wording::label("Working"), turn_phase)
    };
    let time = if work.phase.is_some() {
        format!("Phase observed {observed}")
    } else {
        format!("Response recorded {observed}")
    };
    let detail = if work.round == 0 {
        time
    } else {
        format!("Round {} · {time}", work.round)
    };
    label.with_detail(detail)
}

/// What kind of app a paired device uses.
pub const fn device_kind(kind: DeviceKind) -> Wording {
    Wording::label(match kind {
        DeviceKind::Cli => "Terminal app",
        DeviceKind::Gui => "Desktop app",
        DeviceKind::Mobile => "Mobile app",
        DeviceKind::Other => "Other app",
        DeviceKind::Unknown(_) => "Unknown app",
    })
}

/// Connection state and any action needed from the user.
pub const fn master_phase(phase: MasterPhase, master: Option<MasterId>) -> Wording {
    match phase {
        MasterPhase::Disconnected => {
            Wording::label("Disconnected").with_next(NextStep::Reconnect { master })
        }
        MasterPhase::Connecting => Wording::label("Connecting"),
        MasterPhase::Handshaking => Wording::label("Securing the connection"),
        MasterPhase::Negotiating => Wording::label("Starting the connection"),
        MasterPhase::PairingRequired => {
            Wording::label("Pairing required").with_next(NextStep::Pair)
        }
        MasterPhase::Pairing => Wording::label("Pairing"),
        MasterPhase::Ready => Wording::label("Connected"),
        MasterPhase::Backoff { .. } => Wording::label("Waiting to reconnect"),
        MasterPhase::Revoked => Wording::label("Device access revoked").with_next(NextStep::Pair),
        MasterPhase::VersionMismatch { .. } => {
            Wording::label("App and master versions are incompatible")
                .with_next(NextStep::UpdateApp)
        }
        MasterPhase::WrongMaster => Wording::label("Master identity does not match"),
    }
}

/// How much autonomy the session gives the assistant.
pub const fn mode(mode: Mode) -> Wording {
    Wording::label(match mode {
        Mode::Ask => "Answer questions",
        Mode::Plan => "Plan first",
        Mode::Agent => "Do the work",
        Mode::Unknown(_) => "Unknown mode",
    })
}

/// Final outcome of an approval.
pub const fn approval_outcome(outcome: ApprovalOutcome) -> Wording {
    Wording::label(match outcome {
        ApprovalOutcome::Approved => "Approved",
        ApprovalOutcome::Denied => "Denied",
        ApprovalOutcome::TimedOut => "Approval timed out",
        ApprovalOutcome::CancelledByStop => "Approval cancelled by stop",
        ApprovalOutcome::Interrupted => "Approval interrupted",
        ApprovalOutcome::Unknown(_) => "Unknown approval outcome",
    })
}

/// An approval's current status.
pub const fn approval_state(state: ApprovalState) -> Wording {
    match state {
        ApprovalState::Pending => Wording::label("Waiting for approval"),
        ApprovalState::Approved => approval_outcome(ApprovalOutcome::Approved),
        ApprovalState::Denied => approval_outcome(ApprovalOutcome::Denied),
        ApprovalState::TimedOut => approval_outcome(ApprovalOutcome::TimedOut),
        ApprovalState::CancelledByStop => approval_outcome(ApprovalOutcome::CancelledByStop),
        ApprovalState::Interrupted => approval_outcome(ApprovalOutcome::Interrupted),
        ApprovalState::Unknown(_) => Wording::label("Unknown approval status"),
    }
}

/// The permission a proposed tool use needs.
pub const fn tool_effect(effect: ToolEffect) -> Wording {
    Wording::label(match effect {
        ToolEffect::ReadWorkspace => "Read workspace",
        ToolEffect::WriteWorkspace => "Write to workspace",
        ToolEffect::RunProcess => "Run a command",
        ToolEffect::Network => "Access the network",
        ToolEffect::External => "Access an external service",
        ToolEffect::Unknown(_) => "Unknown permission",
    })
}

/// The result of using a tool.
pub const fn tool_status(status: ToolStatus) -> Wording {
    Wording::label(match status {
        ToolStatus::Ok => "Done",
        ToolStatus::Error => "Failed",
        ToolStatus::TimedOut => "Timed out",
        ToolStatus::Cancelled => "Cancelled",
        ToolStatus::Interrupted => "Interrupted",
        ToolStatus::NotPermitted => "Not permitted",
        ToolStatus::Denied => "Denied",
        ToolStatus::ApprovalTimedOut => "Approval timed out",
        ToolStatus::WorkspaceBusy => "Workspace busy",
        ToolStatus::ResourceBusy => "Shared resource busy",
        ToolStatus::Unknown(_) => "Unknown tool status",
    })
}

/// The requested operation in a workspace.
pub const fn workspace_action(action: WorkspaceAction) -> Wording {
    Wording::label(match action {
        WorkspaceAction::Execute => "Run command",
        WorkspaceAction::Commit => "Commit",
        WorkspaceAction::Apply => "Apply changes",
        WorkspaceAction::Unknown(_) => "Unknown workspace action",
    })
}

/// The result of a workspace operation.
pub const fn workspace_outcome(outcome: WorkspaceOutcome) -> Wording {
    Wording::label(match outcome {
        WorkspaceOutcome::Succeeded => "Succeeded",
        WorkspaceOutcome::Failed => "Failed",
        WorkspaceOutcome::Stopped => "Stopped",
        WorkspaceOutcome::Interrupted => "Interrupted",
        WorkspaceOutcome::Unknown(_) => "Unknown workspace outcome",
    })
}

/// Why an in-progress response stopped producing text.
pub const fn block_abort_reason(reason: client_state::view::BlockAbortReason) -> Wording {
    use client_state::view::BlockAbortReason;
    Wording::label(match reason {
        BlockAbortReason::Interrupted => "Response interrupted",
        BlockAbortReason::ProviderError => "The provider could not finish the response",
        BlockAbortReason::StoppedEmpty => "Stopped before producing text",
        BlockAbortReason::Unknown(_) => "Response text unavailable",
    })
}

/// Where one attempt to run a queue item stands.
pub const fn attempt_state(state: client_state::view::AttemptState) -> Wording {
    use client_state::view::AttemptState;
    Wording::label(match state {
        AttemptState::Started => "Started",
        AttemptState::Finished => "Finished",
        AttemptState::Unknown(_) => "Unknown attempt status",
    })
}
