//! Intent failures, including structured master rejections.
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{
    IntentFailure, IntentStatus, NotFoundEntity, PlanOutcome, PlanRefusal, PreconditionView,
    RpcCode, RpcFailure, RpcFailureDetail, ScratchProblem,
};

use crate::{approval_state, item_state, plural, session_status};

/// The progress or failure of a submitted change.
pub fn intent_status(status: &IntentStatus, master: Option<MasterId>) -> Wording {
    match status {
        IntentStatus::Queued => Wording::label("Waiting to send"),
        IntentStatus::Uncertain => Wording::label("Waiting for confirmation"),
        IntentStatus::Completed(_) => Wording::label("Saved"),
        IntentStatus::Conflict(problem) => conflict(problem, master),
        IntentStatus::Failed(problem) => failure(problem, master),
    }
}

/// Explain a failed request and what the user can do next.
pub fn failure(problem: &IntentFailure, master: Option<MasterId>) -> Wording {
    match problem {
        IntentFailure::UnknownMaster => Wording::label("This master is not registered"),
        IntentFailure::NotConnected => Wording::label("The master is disconnected")
            .with_detail("Your changes are kept. Reconnect to send them.")
            .with_next(NextStep::Reconnect { master }),
        IntentFailure::Busy => Wording::label("Too many requests are in progress")
            .with_detail("Wait a moment, then try again.")
            .with_next(NextStep::Retry),
        IntentFailure::OutboxFull => Wording::label("Too many changes are awaiting confirmation")
            .with_detail("Wait for earlier changes to finish sending.")
            .with_next(NextStep::Retry),
        IntentFailure::EntropyUnavailable => {
            Wording::label("The app could not start a secure request").with_next(NextStep::Retry)
        }
        IntentFailure::InvalidRequest { .. } => Wording::label("Check the entered values"),
        IntentFailure::TooLarge => Wording::label("The request is too large"),
        IntentFailure::Timeout => Wording::label("The master did not answer in time")
            .with_detail("It may be busy or unreachable. Try again.")
            .with_next(NextStep::Retry),
        IntentFailure::ConnectionLost => Wording::label("The connection was lost")
            .with_detail("Your changes are kept. Reconnect to continue.")
            .with_next(NextStep::Reconnect { master }),
        IntentFailure::UnexpectedResponse { .. } => {
            Wording::label("The master sent an unexpected reply").with_next(NextStep::UpdateApp)
        }
        IntentFailure::MalformedResponse => {
            Wording::label("The master sent an unreadable reply").with_next(NextStep::UpdateApp)
        }
        IntentFailure::Rejected(problem) => rpc_failure(problem, master),
        IntentFailure::Conflict(problem) => conflict(problem, master),
        IntentFailure::IdempotencyConflict(_) => {
            Wording::label("This change conflicts with an earlier request")
                .with_next(NextStep::Refresh)
        }
        IntentFailure::Abandoned => Wording::label("The master never confirmed the change")
            .with_detail("Check the current state before sending it again.")
            .with_next(NextStep::Refresh),
        IntentFailure::Discarded => Wording::label("The change was discarded"),
        IntentFailure::UploadFailed => {
            Wording::label("The message could not be uploaded").with_next(NextStep::Retry)
        }
        IntentFailure::MasterUnavailable => Wording::label("This master is no longer available"),
        IntentFailure::ApprovalResolved { state, .. } => approval_state(*state),
        IntentFailure::PlanRefused(refusal) => plan_refusal(*refusal),
    }
}

fn conflict(problem: &RpcFailure, master: Option<MasterId>) -> Wording {
    let reason = rpc_failure(problem, master);
    Wording::label("The change conflicts with current state")
        .with_detail(reason.detail.unwrap_or(reason.headline))
        .with_next(NextStep::Refresh)
}

fn rpc_failure(problem: &RpcFailure, master: Option<MasterId>) -> Wording {
    match &problem.detail {
        RpcFailureDetail::NotFound(entity) => return missing(*entity),
        RpcFailureDetail::Precondition(current) => return precondition(current),
        RpcFailureDetail::Folder(problem) => return crate::folder_problem(*problem),
        RpcFailureDetail::Scratch(problem) => return scratch_problem(*problem),
        RpcFailureDetail::Field(_) | RpcFailureDetail::None => {}
    }
    let wording = match problem.code {
        RpcCode::InvalidRequest => Wording::label("Check the entered values"),
        RpcCode::InvalidFrame => {
            Wording::label("The master could not read the request").with_next(NextStep::UpdateApp)
        }
        RpcCode::UnsupportedMessage => Wording::label("The master does not support this request")
            .with_next(NextStep::UpdateApp),
        RpcCode::PairingRequired => {
            Wording::label("This device needs to be paired").with_next(NextStep::Pair)
        }
        RpcCode::Unauthorized => Wording::label("This device does not have permission")
            .with_detail("Pair this device again from the master."),
        RpcCode::NotFound => {
            Wording::label("The requested resource no longer exists").with_next(NextStep::Refresh)
        }
        RpcCode::PreconditionFailed => {
            Wording::label("The request no longer applies").with_next(NextStep::Refresh)
        }
        RpcCode::IdempotencyConflict => {
            Wording::label("This change conflicts with an earlier request")
                .with_next(NextStep::Refresh)
        }
        RpcCode::ResourceLimit => Wording::label("The master has reached a resource limit"),
        RpcCode::Busy => Wording::label("The master is busy").with_next(NextStep::Retry),
        RpcCode::Unavailable => Wording::label("The master is unavailable")
            .with_detail("It may be stopped or restarting. Reconnect when it is back.")
            .with_next(NextStep::Reconnect { master }),
        RpcCode::SubscriptionError => {
            Wording::label("Live updates are unavailable").with_next(NextStep::Retry)
        }
        RpcCode::Cancelled => Wording::label("The request was cancelled"),
        RpcCode::Timeout => Wording::label("The request timed out").with_next(NextStep::Retry),
        RpcCode::Internal => Wording::label("The master could not finish the request")
            .with_detail("Something went wrong on the master. Try again."),
        RpcCode::Unknown(_) => {
            Wording::label("The master reported an unfamiliar error").with_next(NextStep::UpdateApp)
        }
    };
    if let Some(ms) = problem.retry_after_ms {
        wording.with_detail(format!("Try again in {}.", crate::duration(u64::from(ms))))
    } else {
        wording
    }
}

fn scratch_problem(problem: ScratchProblem) -> Wording {
    Wording::label(match problem {
        ScratchProblem::Missing => "The file no longer exists",
        ScratchProblem::NotFolder => "This is not a folder",
        ScratchProblem::IsFolder => "This is a folder",
        ScratchProblem::NotFile => "This is not a regular file",
        ScratchProblem::Outside => "This leads out of the scratch folder",
        ScratchProblem::NotUtf8 => "This name cannot be opened",
        ScratchProblem::Denied => "hn-code is not allowed to read this",
        ScratchProblem::Changed => "The file keeps changing",
    })
}

fn missing(entity: NotFoundEntity) -> Wording {
    Wording::label(match entity {
        NotFoundEntity::Session => "The session no longer exists",
        NotFoundEntity::Project => "The project no longer exists",
        NotFoundEntity::Item => "The queue item no longer exists",
        NotFoundEntity::Turn => "The response no longer exists",
        NotFoundEntity::Approval => "The approval request no longer exists",
        NotFoundEntity::Blob => "The content is unavailable",
        NotFoundEntity::Profile => "The profile no longer exists",
        NotFoundEntity::Device => "The device no longer exists",
        NotFoundEntity::Invite => "The invitation no longer exists",
        NotFoundEntity::Upload => "The upload is unavailable",
        NotFoundEntity::ToolCall => "The tool call no longer exists",
        NotFoundEntity::Subscription => "Live updates are unavailable",
        NotFoundEntity::Plan => "The plan no longer exists",
        NotFoundEntity::Environment => "The project has no environment set up",
        NotFoundEntity::Unknown(_) => "The requested resource no longer exists",
    })
    .with_next(NextStep::Refresh)
}

/// Why an answer to a plan was not taken.
fn plan_refusal(refusal: PlanRefusal) -> Wording {
    match refusal {
        PlanRefusal::Decided { outcome, .. } => Wording::label(match outcome {
            PlanOutcome::Accepted => "This plan was already accepted",
            PlanOutcome::Rejected => "This plan was already rejected",
            PlanOutcome::Unknown(_) => "This plan was already decided",
        }),
        PlanRefusal::Superseded => Wording::label("A newer version of this plan exists"),
        PlanRefusal::LeafMoved => {
            Wording::label("The conversation has changed since this plan was shown")
                .with_next(NextStep::Refresh)
        }
        PlanRefusal::TurnRunning => Wording::label("Wait until the current response is done"),
        PlanRefusal::LaneNotEmpty => Wording::label("Remove the queued message first"),
    }
}

fn precondition(current: &PreconditionView) -> Wording {
    match current {
        PreconditionView::Revision(_) => {
            Wording::label("The resource changed before this request").with_next(NextStep::Refresh)
        }
        PreconditionView::SessionBusy(status) => Wording::label("The session is busy")
            .with_detail(session_status(*status).headline)
            .with_next(NextStep::Retry),
        PreconditionView::Archived => Wording::label("The session is archived"),
        PreconditionView::ProjectArchived => Wording::label("The project is archived"),
        PreconditionView::AlreadyRegistered(_) => {
            Wording::label("This repository is already registered")
        }
        PreconditionView::NameTaken => Wording::label("This name is already in use"),
        PreconditionView::InUse(count) => Wording::label("The profile is still in use")
            .with_detail(format!(
                "Used by {}.",
                plural(u64::from(*count), "session", "sessions")
            )),
        PreconditionView::ApprovalResolved { state, .. } => {
            Wording::label("The approval was already resolved")
                .with_detail(approval_state(*state).headline)
        }
        PreconditionView::PlanRefused(refusal) => plan_refusal(*refusal),
        PreconditionView::ItemState(state) => Wording::label("The queue item changed")
            .with_detail(item_state(*state).headline)
            .with_next(NextStep::Refresh),
        PreconditionView::UploadOffset(_) => {
            Wording::label("The master received a different amount of content")
                .with_next(NextStep::Retry)
        }
        PreconditionView::UploadIncomplete => {
            Wording::label("The upload is incomplete").with_next(NextStep::Retry)
        }
        PreconditionView::LaneMismatch => {
            Wording::label("Queue items can only move within the same group")
        }
        PreconditionView::ActiveSessions(count) => {
            Wording::label("Archive the project's sessions first").with_detail(format!(
                "{} still active.",
                plural(u64::from(*count), "session", "sessions")
            ))
        }
        PreconditionView::LastDevice => {
            Wording::label("The last active device cannot be revoked remotely")
        }
        PreconditionView::InviteConsumed => {
            Wording::label("The invitation was used, revoked or has expired")
        }
        PreconditionView::CaptureRunning => Wording::label("A capture runs already")
            .with_detail("Wait for it to end, or cancel it."),
        PreconditionView::Environment(problem) => crate::environment_problem(*problem),
        PreconditionView::Other => {
            Wording::label("The request no longer applies").with_next(NextStep::Refresh)
        }
    }
}
