//! The one mapping from client failures to text a person can act on.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;
use client_state::view::{IntentFailure, MutationKind, RpcCode, RpcFailure};

pub(crate) use turn::{ending_lines, human_turn_failure};

mod turn;

pub(crate) fn wording_text(wording: Wording) -> String {
    match wording.detail {
        Some(detail) => with_reason(&wording.headline, &detail),
        None => format!("{}.", wording.headline.trim_end_matches('.')),
    }
}

pub(crate) fn human_failure(failure: &IntentFailure) -> String {
    wording_text(client_present::failure(failure, None))
}

pub(crate) fn human_rpc(rpc: &RpcFailure) -> String {
    human_failure(&IntentFailure::Rejected(rpc.clone()))
}

/// Why a master refused a connection link.
pub(crate) fn human_pairing(rpc: &RpcFailure) -> String {
    match rpc.code {
        RpcCode::Unauthorized | RpcCode::PairingRequired | RpcCode::NotFound => {
            "The master did not accept this connection link. It may be used, expired or revoked; \
             create a new one."
                .into()
        }
        RpcCode::Busy | RpcCode::ResourceLimit => {
            "The master refused too many attempts. Wait a few minutes, then use a new connection \
             link."
                .into()
        }
        RpcCode::InvalidRequest
        | RpcCode::InvalidFrame
        | RpcCode::UnsupportedMessage
        | RpcCode::PreconditionFailed
        | RpcCode::IdempotencyConflict
        | RpcCode::Unavailable
        | RpcCode::Timeout
        | RpcCode::Cancelled
        | RpcCode::Internal
        | RpcCode::SubscriptionError
        | RpcCode::Unknown(_) => human_rpc(rpc),
    }
}

/// The parts as one text; each part before another one ends as a sentence.
pub(crate) fn sentences(parts: impl IntoIterator<Item = String>) -> String {
    let mut text = String::new();
    for part in parts {
        if !text.is_empty() {
            text.push_str(if text.ends_with(['.', '!', '?', '…']) {
                " "
            } else {
                ". "
            });
        }
        text.push_str(&part);
    }
    text
}

/// `context` with the lower layer's short reason, for errors that arrive as text.
pub(crate) fn with_reason(context: &str, reason: &str) -> String {
    let reason = reason.trim().trim_end_matches('.');
    if reason.is_empty() {
        format!("{context}.")
    } else {
        format!("{context}: {reason}.")
    }
}

pub(crate) fn failure_title(kind: MutationKind) -> Option<&'static str> {
    Some(match kind {
        MutationKind::RenameSession => "Session not renamed",
        MutationKind::ArchiveSession => "Session not archived",
        MutationKind::UnarchiveSession => "Session not unarchived",
        MutationKind::DeleteSession => "Session not deleted",
        MutationKind::UpdateProject => "Project not saved",
        MutationKind::ArchiveProject => "Project not archived",
        MutationKind::UnarchiveProject => "Project not restored",
        MutationKind::SetActiveBranch => "Conversation path not changed",
        MutationKind::Summarise => "Conversation not summarised",
        MutationKind::SelectContextRoot => "Summary not changed",
        MutationKind::Regenerate => "Response not regenerated",
        MutationKind::EditAndResend => "Edited message not sent",
        MutationKind::MoveQueueItem => "Item not moved",
        MutationKind::ReplaceQueueItem => "Message not updated",
        MutationKind::SetQueueItemOptions => "Delivery options not updated",
        MutationKind::CancelQueueItem => "Item not cancelled",
        MutationKind::Retry => "Item not retried",
        MutationKind::RespondPlan | MutationKind::RespondSummaryChoice => "Answer not sent",
        MutationKind::Stop => "Work did not stop",
        MutationKind::RespondApproval
        | MutationKind::SendTurn
        | MutationKind::RegisterProject
        | MutationKind::CreateSession
        | MutationKind::SetPolicy
        | MutationKind::GenerateTitle
        | MutationKind::AddProfile
        | MutationKind::UpdateProfile
        | MutationKind::SetProfileSecret
        | MutationKind::Execute
        | MutationKind::CreateInvite
        | MutationKind::RevokeInvite
        | MutationKind::RenameDevice
        | MutationKind::RevokeDevice => return None,
    })
}
