//! Requests the pane tracks, and what their failures say.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::view::{IntentFailure, PreconditionView, RpcFailureDetail};

/// What a tracked intent was for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Request {
    Pair(MasterId),
    Devices(MasterId),
    Invites(MasterId),
    Rename(MasterId),
    RevokeDevice(MasterId),
    /// Revokes this device before the master is removed.
    RevokeSelf(MasterId),
    CreateInvite(MasterId),
    RevokeInvite(MasterId),
}

impl Request {
    pub(crate) const fn master(self) -> MasterId {
        match self {
            Self::Pair(master)
            | Self::Devices(master)
            | Self::Invites(master)
            | Self::Rename(master)
            | Self::RevokeDevice(master)
            | Self::RevokeSelf(master)
            | Self::CreateInvite(master)
            | Self::RevokeInvite(master) => master,
        }
    }

    const fn action(self) -> &'static str {
        match self {
            Self::Pair(_) => "Pairing failed",
            Self::Devices(_) => "Devices could not be listed",
            Self::Invites(_) => "Invites could not be listed",
            Self::Rename(_) => "The device was not renamed",
            Self::RevokeDevice(_) => "The device was not revoked",
            Self::RevokeSelf(_) => "This device was not revoked, so the master was kept",
            Self::CreateInvite(_) => "No invite was created",
            Self::RevokeInvite(_) => "The invite was not revoked",
        }
    }
}

/// What the pane says when `request` fails with `failure`.
pub(crate) fn failure_text(request: Request, failure: &IntentFailure) -> String {
    let action = request.action();
    let reason = match failure {
        IntentFailure::Conflict(rpc) | IntentFailure::Rejected(rpc) => match rpc.detail {
            RpcFailureDetail::Precondition(PreconditionView::LastDevice) => String::from(
                "it is the master's last active device; revoke it on the master itself",
            ),
            RpcFailureDetail::Precondition(PreconditionView::InviteConsumed) => {
                String::from("the invite was used, expired or revoked; create a new one")
            }
            _ => rpc.message.clone(),
        },
        IntentFailure::NotConnected | IntentFailure::ConnectionLost => {
            String::from("the master is not connected; connect it and try again")
        }
        other => other.to_string(),
    };
    format!("{action}: {reason}")
}
