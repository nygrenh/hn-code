//! Devices and invites to their wire views; no code or key material is carried.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use catalog::{Device, Invite, InviteState};
use id_base::DeviceId;
use protocol::{DeviceInfo, InviteInfoW, IsSelf};

use super::{actor, millis};

pub(crate) fn device_info(device: &Device, this: Option<DeviceId>) -> DeviceInfo {
    let parts = device.parts();
    DeviceInfo {
        device_id: parts.device_id,
        name: parts.name.as_str().to_owned(),
        kind: protocol::DeviceKind::new(match parts.kind {
            catalog::DeviceKind::Cli => 1,
            catalog::DeviceKind::Gui => 2,
            catalog::DeviceKind::Mobile => 3,
            catalog::DeviceKind::Other => 4,
        }),
        paired_at_ms: millis(parts.paired_at),
        paired_via: parts.paired_via_invite,
        last_seen_ms: millis(parts.last_seen_at.unwrap_or(parts.paired_at)),
        revoked_at_ms: parts.revocation.map(|revocation| millis(revocation.at)),
        revoked_by: parts.revocation.map(|revocation| actor(revocation.by)),
        this_connection: if this == Some(parts.device_id) {
            IsSelf::Yes
        } else {
            IsSelf::No
        },
        ext: Vec::new(),
    }
}

/// An invite without its code; a used invite names its device.
pub(crate) fn invite_info(invite: &Invite) -> InviteInfoW {
    let parts = invite.parts();
    let (used_at_ms, used_by) = match parts.state {
        InviteState::Used { at, device } => (Some(millis(at)), Some(device)),
        InviteState::Open | InviteState::Exhausted | InviteState::Cancelled => (None, None),
    };
    InviteInfoW {
        invite_id: parts.invite_id,
        label: parts.label.as_str().to_owned(),
        created_by: actor(parts.created_by),
        expires_at_ms: millis(parts.expires_at),
        used_at_ms,
        used_by,
        attempts_left: parts.attempts_left.get(),
    }
}
