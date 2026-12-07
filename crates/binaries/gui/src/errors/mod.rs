//! The one mapping from client failures to text a person can act on.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;
use client_state::view::{IntentFailure, RpcCode, RpcFailure};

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

/// `context` with the lower layer's short reason, for errors that arrive as text.
pub(crate) fn with_reason(context: &str, reason: &str) -> String {
    let reason = reason.trim().trim_end_matches('.');
    if reason.is_empty() {
        format!("{context}.")
    } else {
        format!("{context}: {reason}.")
    }
}
