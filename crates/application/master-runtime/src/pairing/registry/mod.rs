//! Device registry and invite revocation (S3-1 §7.4): attributed, idempotent commands.
use crate::prelude::*;

use catalog::{
    Actor, CancelInvite, Device, DeviceName, IdempotencyOutcome, IdempotencyRef, IdempotentWrite,
    Invite, RenameDevice, RevokeDevice, RevokeOrigin,
};
use id_base::{DeviceId, IdempotencyKey, InviteId};

use crate::{
    CommandOutcome,
    digest::{CommandIdentity, reference},
    shared::Shared,
    startup::now,
};

/// Whether `reference` was already recorded for this command; a different command under
/// the same key is `IdempotencyConflict`.
async fn replayed(
    shared: &Shared,
    identity: &CommandIdentity,
    reference: IdempotencyRef,
    what: &'static str,
) -> Result<bool, Error> {
    let Some(record) = shared
        .call(
            shared.store().idempotency_lookup(reference),
            "idempotency read failed",
        )
        .await?
    else {
        return Ok(false);
    };
    let (kind, digest) = identity.peek();
    record
        .replay(&kind, &digest)
        .map_err(|source| Error::catalog(source, what))?;
    Ok(true)
}

fn write(
    identity: CommandIdentity,
    reference: IdempotencyRef,
    at: time_base::Timestamp,
    outcome: &[u8],
) -> Result<IdempotentWrite, Error> {
    Ok(IdempotentWrite {
        claim: identity.claim(reference, at),
        outcome: IdempotencyOutcome::try_from(outcome.to_vec())
            .map_err(|source| Error::catalog(source, "invalid outcome"))?,
    })
}

/// Cancels an open invite; a used or expired one is returned unchanged.
pub(crate) async fn revoke_invite(
    shared: &Shared,
    invite_id: InviteId,
    by: Actor,
    key: IdempotencyKey,
) -> Result<CommandOutcome<Invite>, Error> {
    let identity = CommandIdentity::new("revoke_invite")?.field(invite_id.as_bytes());
    let reference = reference(by, shared.master_id, key);
    if replayed(shared, &identity, reference, "invite revoke replay refused").await? {
        let invite = shared
            .call(shared.store().get_invite(invite_id), "invite read failed")
            .await?;
        return Ok(CommandOutcome {
            value: invite,
            replayed: true,
        });
    }
    let at = now()?;
    let write = write(identity, reference, at, invite_id.as_bytes())?;
    let invite = shared
        .call(
            shared
                .store()
                .cancel_invite(CancelInvite { invite_id, at }, write),
            "invite not revoked",
        )
        .await?;
    shared.invite_codes.forget(invite_id);
    Ok(CommandOutcome {
        value: invite,
        replayed: false,
    })
}

/// Renames a device, revoked ones included.
pub(crate) async fn rename_device(
    shared: &Shared,
    device_id: DeviceId,
    name: DeviceName,
    by: Actor,
    key: IdempotencyKey,
) -> Result<CommandOutcome<Device>, Error> {
    let identity = CommandIdentity::new("rename_device")?
        .field(device_id.as_bytes())
        .field(name.as_str().as_bytes());
    let reference = reference(by, shared.master_id, key);
    if replayed(shared, &identity, reference, "device rename replay refused").await? {
        return Ok(CommandOutcome {
            value: device(shared, device_id).await?,
            replayed: true,
        });
    }
    let at = now()?;
    let write = write(identity, reference, at, device_id.as_bytes())?;
    let device = shared
        .call(
            shared
                .store()
                .rename_device(RenameDevice { device_id, name }, write),
            "device not renamed",
        )
        .await?;
    Ok(CommandOutcome {
        value: device,
        replayed: false,
    })
}

/// Revokes a device over a control connection; the last unrevoked device is refused.
pub(crate) async fn revoke_device(
    shared: &Shared,
    device_id: DeviceId,
    by: Actor,
    key: IdempotencyKey,
) -> Result<CommandOutcome<Device>, Error> {
    let identity = CommandIdentity::new("revoke_device")?.field(device_id.as_bytes());
    let reference = reference(by, shared.master_id, key);
    if replayed(shared, &identity, reference, "device revoke replay refused").await? {
        return Ok(CommandOutcome {
            value: device(shared, device_id).await?,
            replayed: true,
        });
    }
    let at = now()?;
    let write = write(identity, reference, at, device_id.as_bytes())?;
    let command = RevokeDevice {
        device_id,
        by,
        at,
        origin: RevokeOrigin::Remote,
    };
    let device = shared
        .call(
            shared.store().revoke_device(command, Some(write)),
            "device not revoked",
        )
        .await?;
    Ok(CommandOutcome {
        value: device,
        replayed: false,
    })
}

/// What a local revocation did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LocalRevocation {
    /// The device is revoked now.
    Revoked(Device),
    /// It was revoked before; nothing changed.
    AlreadyRevoked(Device),
}

/// Revokes a device for the local master CLI, which may revoke the last one. Not
/// idempotency-keyed: repeating it is `AlreadyRevoked`.
pub(crate) async fn revoke_device_locally(
    shared: &Shared,
    device_id: DeviceId,
) -> Result<LocalRevocation, Error> {
    let current = device(shared, device_id).await?;
    if current.is_revoked() {
        return Ok(LocalRevocation::AlreadyRevoked(current));
    }
    let command = RevokeDevice {
        device_id,
        by: Actor::Master,
        at: now()?,
        origin: RevokeOrigin::LocalCli,
    };
    let device = shared
        .call(
            shared.store().revoke_device(command, None),
            "device not revoked",
        )
        .await?;
    Ok(LocalRevocation::Revoked(device))
}

async fn device(shared: &Shared, device_id: DeviceId) -> Result<Device, Error> {
    shared
        .call(shared.store().get_device(device_id), "device read failed")
        .await
}
