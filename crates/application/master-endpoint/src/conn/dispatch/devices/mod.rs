//! Invites and the device registry over control RPC (S3-2 §3.2, S3-1 §7.4).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use catalog::DeviceName;
use observe_base::tracing::info;
use protocol::{
    ClientBody, DeviceList, DeviceUpdated, InviteList, InviteRevoked, RenameDevice, RevokeDevice,
    RevokeInvite, ServerBody, WireError,
};

use super::{failed, limit};
use crate::{conn::Conn, wire::outbound};

/// Most devices one `DeviceList` carries.
const MAX_DEVICES: u16 = 256;
/// Most invites one `InviteList` carries.
const MAX_INVITES: u16 = 64;

pub(super) async fn list_devices(conn: &Conn) -> Result<ServerBody, WireError> {
    let devices = conn
        .shared
        .runtime
        .list_devices(limit(MAX_DEVICES)?)
        .await
        .map_err(failed(conn, protocol::Kind::LIST_DEVICES))?;
    let this = conn.device();
    Ok(ServerBody::DeviceList(DeviceList {
        devices: devices
            .iter()
            .map(|device| outbound::device_info(device, this))
            .collect(),
    }))
}

pub(super) async fn list_invites(conn: &Conn) -> Result<ServerBody, WireError> {
    let invites = conn
        .shared
        .runtime
        .list_invites(limit(MAX_INVITES)?)
        .await
        .map_err(failed(conn, protocol::Kind::LIST_INVITES))?;
    Ok(ServerBody::InviteList(InviteList {
        invites: invites.iter().map(outbound::invite_info).collect(),
    }))
}

pub(super) async fn revoke_invite(
    conn: &Conn,
    body: &RevokeInvite,
) -> Result<ServerBody, WireError> {
    let outcome = conn
        .shared
        .runtime
        .revoke_invite(body.invite_id, conn.catalog_actor(), body.idempotency_key)
        .await
        .map_err(failed(conn, protocol::Kind::REVOKE_INVITE))?;
    Ok(ServerBody::InviteRevoked(InviteRevoked {
        invite_id: body.invite_id,
        replayed: outbound::replayed(outcome.replayed),
    }))
}

pub(super) async fn rename_device(
    conn: &Conn,
    body: &RenameDevice,
) -> Result<ServerBody, WireError> {
    let name = DeviceName::try_from(body.name.as_str())
        .map_err(|_rejected| crate::wire::errors::malformed_request("name"))?;
    let outcome = conn
        .shared
        .runtime
        .rename_device(
            body.device_id,
            name,
            conn.catalog_actor(),
            body.idempotency_key,
        )
        .await
        .map_err(failed(conn, protocol::Kind::RENAME_DEVICE))?;
    Ok(ServerBody::DeviceUpdated(DeviceUpdated {
        device: outbound::device_info(&outcome.value, conn.device()),
        replayed: outbound::replayed(outcome.replayed),
    }))
}

/// Commits the revocation, then closes the device's other live connections. The caller's
/// own connection closes after this reply (see [`closes_own`]).
pub(super) async fn revoke_device(
    conn: &Conn,
    body: &RevokeDevice,
) -> Result<ServerBody, WireError> {
    let outcome = conn
        .shared
        .runtime
        .revoke_device(body.device_id, conn.catalog_actor(), body.idempotency_key)
        .await
        .map_err(failed(conn, protocol::Kind::REVOKE_DEVICE))?;
    let closed = conn.shared.admission.revoke(body.device_id, conn.slot_id());
    info!(device = %body.device_id, closed, "device revoked");
    Ok(ServerBody::DeviceUpdated(DeviceUpdated {
        device: outbound::device_info(&outcome.value, conn.device()),
        replayed: outbound::replayed(outcome.replayed),
    }))
}

/// Whether `body` revokes the requesting connection's own device.
pub(super) fn closes_own(conn: &Conn, body: &ClientBody) -> bool {
    match body {
        ClientBody::RevokeDevice(revoke) => conn.device() == Some(revoke.device_id),
        _ => false,
    }
}
