//! Labels for connection, conversation and action state.
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{
    ApprovalOutcome, ApprovalState, DeviceKind, ItemState, MasterPhase, Mode, SessionStatus,
    ToolEffect, ToolStatus, TurnPhase, VersionSkew, WorkStatus, WorkspaceOutcome,
};

/// Conversation status in session lists.
pub const fn session_status(status: SessionStatus) -> Wording {
    Wording::label(match status {
        SessionStatus::Idle => "Idle",
        SessionStatus::Queued => "Queued",
        SessionStatus::Running => "Working",
        SessionStatus::AwaitingApproval => "Waiting for approval",
        SessionStatus::AwaitingChoice => crate::choice_waiting(),
        SessionStatus::Error => "Needs attention",
        SessionStatus::Unknown(_) => "Unknown session status",
    })
}

/// The short session-list badge; `None` when the status needs no mention.
pub const fn session_badge(status: SessionStatus) -> Option<&'static str> {
    match status {
        SessionStatus::Running => Some("Working"),
        SessionStatus::AwaitingApproval | SessionStatus::AwaitingChoice => Some("Needs you"),
        SessionStatus::Error => Some("Failed"),
        SessionStatus::Idle | SessionStatus::Queued | SessionStatus::Unknown(_) => None,
    }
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

/// The current phase of a response; `ahead` requests go to the model before it.
pub fn turn_phase(phase: TurnPhase, ahead: Option<u32>) -> Wording {
    if let (TurnPhase::QueuedForModel, Some(ahead @ 1..)) = (phase, ahead) {
        return Wording {
            headline: format!("Waiting for the model, {ahead} ahead").into(),
            detail: None,
            next: None,
        };
    }
    Wording::label(match phase {
        TurnPhase::WaitingForModel | TurnPhase::QueuedForModel => "Waiting for the model",
        TurnPhase::Streaming => "Writing a response",
        TurnPhase::RunningTool => "Using a tool",
        TurnPhase::AwaitingApproval => "Waiting for approval",
        TurnPhase::WaitingForWorkspace => "Waiting for the workspace",
        TurnPhase::WaitingForResource => "Waiting for other sessions",
        TurnPhase::Stopping => "Stopping",
        TurnPhase::Unknown(_) => "Working",
    })
}

/// Live response wording. The shell supplies the formatted observation time
/// so it can apply its own clock and timezone policy.
pub fn work_status(work: WorkStatus, observed: &str) -> Wording {
    let label = if work.summary.is_some() {
        Wording::label("Summarising earlier messages")
    } else if work.waiting_on.is_some() {
        turn_phase(TurnPhase::AwaitingApproval, None)
    } else {
        work.phase.map_or_else(
            || Wording::label("Working"),
            |phase| turn_phase(phase, work.ahead),
        )
    };
    let time = if work.phase.is_some() {
        format!("Phase observed {observed}")
    } else {
        format!("Response recorded {observed}")
    };
    let detail = if work.round == 0 {
        time
    } else {
        format!("Round {}, {}", work.round, Case::Lower.apply(&time))
    };
    let wait = work.phase.filter(|phase| {
        let waits = [TurnPhase::QueuedForModel, TurnPhase::WaitingForResource];
        work.summary.is_some() && waits.contains(phase)
    });
    let detail = wait.map_or(detail.clone(), |phase| {
        let wait = turn_phase(phase, work.ahead).headline;
        format!("{wait}. {detail}")
    });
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
pub fn master_phase(phase: MasterPhase, master: Option<MasterId>) -> Wording {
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
        MasterPhase::VersionMismatch { .. } => version_mismatch(phase, false, master),
        MasterPhase::WrongMaster => Wording::label("Master identity does not match"),
    }
}

/// What a protocol mismatch means and the step that fixes it.
///
/// `local` is whether the master runs on this computer: an older master there only
/// needs a restart after an update, a remote one needs updating where it runs.
pub fn version_mismatch(phase: MasterPhase, local: bool, master: Option<MasterId>) -> Wording {
    match phase.version_skew() {
        Some(VersionSkew::AppOlder) => Wording::label("This app is older than the master")
            .with_detail("Update hn-code on this computer to the master's version.")
            .with_next(NextStep::UpdateApp),
        Some(VersionSkew::MasterOlder) if local => {
            Wording::label("The master on this computer is still the old version")
                .with_detail("Restart it so it runs the version you installed.")
                .with_next(NextStep::RestartMaster { master })
        }
        Some(VersionSkew::MasterOlder) => Wording::label("The master is older than this app")
            .with_detail("Update hn-code on the computer the master runs on.")
            .with_next(NextStep::UpdateMaster),
        Some(VersionSkew::Unknown) | None => {
            Wording::label("App and master versions are incompatible")
                .with_detail("Install the same hn-code version on both.")
        }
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
        ToolEffect::ReadWorkspace => "Read project files",
        ToolEffect::WriteWorkspace => "Edit project files",
        ToolEffect::RunProcess => "Run a command",
        ToolEffect::Network | ToolEffect::External => "Use something outside the project",
        ToolEffect::Delegates => "Run a script",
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
        ToolStatus::EnvironmentChanged => "Project environment changed",
        ToolStatus::Unknown(_) => "Unknown tool status",
    })
}

/// Another running session works in the same project folder.
pub const fn folder_shared() -> Wording {
    Wording::label("Another session is working in this folder")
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
