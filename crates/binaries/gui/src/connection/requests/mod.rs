//! Requests the pane tracks, and what their failures say.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::view::IntentFailure;

use crate::errors::{human_failure, human_pairing};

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
            Self::Pair(_) => "Connecting failed",
            Self::Devices(_) => "Devices could not be listed",
            Self::Invites(_) => "Connection links could not be listed",
            Self::Rename(_) => "The device was not renamed",
            Self::RevokeDevice(_) => "The device was not revoked",
            Self::RevokeSelf(_) => "This device was not revoked, so the master was kept",
            Self::CreateInvite(_) => "No connection link was created",
            Self::RevokeInvite(_) => "The connection link was not revoked",
        }
    }
}

/// What the pane says when `request` fails with `failure`.
pub(super) fn failure_wording(
    request: Request,
    failure: &IntentFailure,
) -> client_present::Wording {
    let action = request.action();
    let reason = if let (Request::Pair(_), IntentFailure::Rejected(rpc)) = (request, failure) {
        human_pairing(rpc)
    } else {
        human_failure(failure)
    };
    client_present::Wording::label(action).with_detail(reason)
}
