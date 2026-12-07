//! The pairing service (S3-1 §7.3, §7.4): invites stored as salted hashes, redemption,
//! and the device registry checks. A plaintext code is never stored or logged.
use crate::prelude::*;

use catalog::{
    Actor, Device, DeviceStaticPub, IdempotencyOutcome, IdempotentWrite, InviteCode,
    InviteCodeSalt, InviteStatus, NewInvite, RedeemInvite, RedeemOutcome,
};
use id_base::{IdempotencyKey, InviteId};
use observe_base::tracing::warn;
use time_base::Timestamp;

use crate::{
    CommandOutcome, CreateInvite, InviteCreated, PairOutcome, PairRequest,
    digest::{CommandIdentity, invite_code_hash, reference},
    ids::{self, random_bytes},
    shared::Shared,
    startup::now,
};

pub(crate) use codes::InviteCodes;
pub use registry::LocalRevocation;
pub(crate) use registry::{rename_device, revoke_device, revoke_device_locally, revoke_invite};

mod codes;
mod registry;

/// Creates a single-use invite. `key` is `None` for the local `hn-code-master invite`.
/// A replay returns the same code while the invite is open and this process kept it.
pub(crate) async fn create_invite(
    shared: &Shared,
    static_pub: [u8; 32],
    command: CreateInvite,
    by: Actor,
    key: Option<IdempotencyKey>,
) -> Result<CommandOutcome<InviteCreated>, Error> {
    let identity = CommandIdentity::new("create_invite")?
        .field(command.label.as_str().as_bytes())
        .field(&command.ttl.duration().as_secs().to_be_bytes());
    let reference = key.map(|key| reference(by, shared.master_id, key));
    if let Some(reference) = reference
        && let Some(record) = shared
            .call(
                shared.store().idempotency_lookup(reference),
                "idempotency read failed",
            )
            .await?
    {
        let (kind, digest) = identity.peek();
        let outcome = record
            .replay(&kind, &digest)
            .map_err(|source| Error::catalog(source, "invite replay refused"))?;
        let invite_id = InviteId::try_from(outcome.as_bytes())
            .map_err(|source| master_runtime_err!(Internal, "stored outcome is invalid", source))?;
        let invite = shared
            .call(shared.store().get_invite(invite_id), "invite read failed")
            .await?;
        let at = now()?;
        let code = (invite.status(at) == InviteStatus::Open)
            .then(|| shared.invite_codes.recall(invite_id, at))
            .flatten();
        return Ok(CommandOutcome {
            value: InviteCreated {
                invite,
                code,
                master_id: shared.master_id,
                master_static_pub: static_pub,
            },
            replayed: true,
        });
    }
    let invite_id = ids::mint(InviteId::random)?;
    let code = InviteCode::from_bytes(random_bytes()?);
    let salt = InviteCodeSalt::from_bytes(random_bytes()?);
    let at = now()?;
    let new = NewInvite {
        invite_id,
        code_hash: invite_code_hash(&salt, &code),
        salt,
        label: command.label,
        created_by: by,
        created_at: at,
        ttl: command.ttl,
    };
    // The outcome is the invite id only; the code never reaches storage.
    let write = match reference {
        Some(reference) => Some(IdempotentWrite {
            claim: identity.claim(reference, at),
            outcome: IdempotencyOutcome::try_from(invite_id.as_bytes().to_vec())
                .map_err(|source| Error::catalog(source, "invalid outcome"))?,
        }),
        None => None,
    };
    let invite = shared
        .call(
            shared.store().create_invite(new, write),
            "invite not created",
        )
        .await?;
    if key.is_some() {
        shared
            .invite_codes
            .remember(invite_id, code.clone(), invite.parts().expires_at, at);
    }
    Ok(CommandOutcome {
        value: InviteCreated {
            invite,
            code: Some(code),
            master_id: shared.master_id,
            master_static_pub: static_pub,
        },
        replayed: false,
    })
}

/// Redeems an invite: the code is hashed with the invite's own salt, then the store
/// checks it, burning an attempt when it is wrong.
pub(crate) async fn redeem_invite(
    shared: &Shared,
    request: PairRequest,
    at: Timestamp,
) -> Result<PairOutcome, Error> {
    let invite = shared
        .call(
            shared.store().get_invite(request.invite_id),
            "invite read failed",
        )
        .await?;
    let presented = invite_code_hash(&invite.parts().salt, &request.code);
    let command = RedeemInvite {
        invite_id: request.invite_id,
        presented,
        device: request.device,
        at,
    };
    let outcome = shared
        .call(shared.store().redeem_invite(command), "invite not redeemed")
        .await?;
    Ok(match outcome {
        RedeemOutcome::Paired(device) => {
            shared.invite_codes.forget(request.invite_id);
            shared.feeds.bump();
            PairOutcome::Paired(device)
        }
        RedeemOutcome::Rejected(rejection) => PairOutcome::Rejected(rejection),
    })
}

/// Admits a connection's static key: it must belong to a recorded, unrevoked device.
/// `last_seen_at` is refreshed at most every `LAST_SEEN_WRITE_INTERVAL`.
pub(crate) async fn authorize_device(
    shared: &Shared,
    static_pub: DeviceStaticPub,
) -> Result<Device, Error> {
    let device = shared
        .call(
            shared.store().get_device(static_pub.device_id()),
            "device read failed",
        )
        .await?;
    device
        .ensure_authorized()
        .map_err(|source| Error::catalog(source, "device is not authorized"))?;
    let at = now()?;
    if device.last_seen_due(at) {
        let touched = shared
            .call(
                shared
                    .store()
                    .touch_device_last_seen(device.parts().device_id, at),
                "last seen not recorded",
            )
            .await;
        if let Err(error) = touched {
            warn!(error = %error, "device last seen not recorded");
        }
    }
    Ok(device)
}
