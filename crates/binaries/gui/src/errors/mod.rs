//! The one mapping from client failures to text a person can act on.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{
    IntentFailure, NotFoundEntity, PreconditionView, RpcCode, RpcFailure, RpcFailureDetail,
};

pub(crate) use turn::{ending_lines, human_turn_failure};

mod turn;

/// What `failure` means and what to do next. Never shows codes or internals.
pub(crate) fn human_failure(failure: &IntentFailure) -> String {
    match failure {
        IntentFailure::UnknownMaster => "That master is no longer registered here.".into(),
        IntentFailure::NotConnected => {
            "The master is not connected. Connect it and try again.".into()
        }
        IntentFailure::Busy => {
            "hn-code is busy sending other changes. Try again in a moment.".into()
        }
        IntentFailure::OutboxFull => {
            "Too many changes are waiting for the master. Reconnect it and let them finish.".into()
        }
        IntentFailure::EntropyUnavailable => {
            "This computer could not provide secure randomness. Try again.".into()
        }
        IntentFailure::InvalidRequest { field } => {
            format!("The {} is not valid. Check it and try again.", plain(field))
        }
        IntentFailure::TooLarge => "That is too large to send. Shorten it and try again.".into(),
        IntentFailure::Timeout => "The master took too long to answer. Try again.".into(),
        IntentFailure::ConnectionLost => {
            "The connection to the master dropped. Reconnect and try again.".into()
        }
        IntentFailure::UnexpectedResponse { .. } | IntentFailure::MalformedResponse => {
            "The master answered in a way this version of hn-code does not understand. \
             Update hn-code and the master."
                .into()
        }
        IntentFailure::Rejected(rpc) | IntentFailure::Conflict(rpc) => human_rpc(rpc),
        IntentFailure::IdempotencyConflict(_) => {
            "This change clashed with an earlier one. Start it again.".into()
        }
        IntentFailure::Abandoned => {
            "The master never confirmed the change. Check its state, then try again.".into()
        }
        IntentFailure::Discarded => "The change was discarded.".into(),
        IntentFailure::UploadFailed => "The long message could not be uploaded. Try again.".into(),
        IntentFailure::MasterUnavailable => {
            "This master can no longer be used. Remove it and pair again.".into()
        }
        IntentFailure::ApprovalResolved { state, .. } => {
            format!("Someone already answered this approval ({state}).")
        }
        _ => "Something went wrong. Try again.".into(),
    }
}

/// What a master's refusal means. The master's own wording is never shown.
pub(crate) fn human_rpc(rpc: &RpcFailure) -> String {
    match &rpc.detail {
        RpcFailureDetail::Precondition(view) => return human_precondition(view),
        RpcFailureDetail::NotFound(entity) => return missing(*entity),
        RpcFailureDetail::Field(field) => {
            return format!("The {} is not valid. Check it and try again.", plain(field));
        }
        _ => {}
    }
    match rpc.code {
        RpcCode::InvalidRequest => "The master did not accept that. Check it and try again.".into(),
        RpcCode::PairingRequired => {
            "This device is not paired with the master. Pair again with a new connection link."
                .into()
        }
        RpcCode::Unauthorized => "This device is not allowed to do that.".into(),
        RpcCode::NotFound => "That no longer exists on the master.".into(),
        RpcCode::PreconditionFailed => {
            "It changed on the master first. Refresh and try again.".into()
        }
        RpcCode::IdempotencyConflict => {
            "This change clashed with an earlier one. Start it again.".into()
        }
        RpcCode::ResourceLimit => {
            "The master reached a limit. Remove something or try again later.".into()
        }
        RpcCode::Busy => match rpc.retry_after_ms {
            Some(ms) => format!("The master is busy. Try again in {} s.", ms.div_ceil(1000)),
            None => "The master is busy. Try again in a moment.".into(),
        },
        RpcCode::Unavailable => "The master cannot do that right now. Try again shortly.".into(),
        RpcCode::Timeout => "The master took too long to answer. Try again.".into(),
        RpcCode::Cancelled => "The request was cancelled.".into(),
        RpcCode::Internal => {
            "The master had an internal problem. Check its log, then try again.".into()
        }
        RpcCode::InvalidFrame | RpcCode::UnsupportedMessage | RpcCode::SubscriptionError => {
            "hn-code and the master do not fully agree. Update both and try again.".into()
        }
        _ => "The master refused the request.".into(),
    }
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
        _ => human_rpc(rpc),
    }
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

fn human_precondition(view: &PreconditionView) -> String {
    match view {
        PreconditionView::Revision(_) | PreconditionView::ItemState(_) => {
            "Someone changed it first. Refresh and try again.".into()
        }
        PreconditionView::SessionBusy(_) => {
            "The session is busy. Try again when it is idle.".into()
        }
        PreconditionView::Archived => "The session is archived. Unarchive it first.".into(),
        PreconditionView::ProjectArchived => "The project is archived. Unarchive it first.".into(),
        PreconditionView::AlreadyRegistered(_) => "That repository is already registered.".into(),
        PreconditionView::NameTaken => "That name is taken. Choose another.".into(),
        PreconditionView::InUse(count) => {
            format!("It is still used by {count} session(s). Remove those first.")
        }
        PreconditionView::ActiveSessions(count) => {
            format!("{count} session(s) are still active. Archive or delete them first.")
        }
        PreconditionView::ApprovalResolved { .. } => {
            "Someone already answered this approval.".into()
        }
        PreconditionView::LastDevice => {
            "It is the master's last active device. Revoke it on the master itself.".into()
        }
        PreconditionView::InviteConsumed => {
            "The connection link was used, expired or revoked. Create a new one.".into()
        }
        PreconditionView::UploadOffset(_) | PreconditionView::UploadIncomplete => {
            "The upload did not finish. Try again.".into()
        }
        PreconditionView::LaneMismatch => "That cannot move to another lane.".into(),
        _ => "The master could not do that in its current state.".into(),
    }
}

fn missing(entity: NotFoundEntity) -> String {
    let what = match entity {
        NotFoundEntity::Session => "session",
        NotFoundEntity::Project => "project",
        NotFoundEntity::Profile => "model profile",
        NotFoundEntity::Device => "device",
        NotFoundEntity::Invite => "connection link",
        NotFoundEntity::Approval => "approval",
        _ => "item",
    };
    format!("That {what} no longer exists on the master.")
}

/// A field name as words: `repo_path` becomes `repo path`.
fn plain(field: &str) -> String {
    field.replace(['_', '.'], " ")
}
