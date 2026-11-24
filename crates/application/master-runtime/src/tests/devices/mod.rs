//! Device rename and revocation, invite listing and revocation.
use crate::prelude::*;

use std::time::Duration;

use catalog::{
    Actor, DeviceKind, DeviceName, DeviceStaticPub, InviteLabel, InviteRejection, InviteState,
    InviteTtl, NewDevice, PageLimit, Precondition,
};
use id_base::{DeviceId, InviteId};

use super::fixtures::{Env, key, shutdown};
use crate::{CreateInvite, LocalRevocation, MasterRuntime, PairOutcome, PairRequest};

fn invite_command() -> CreateInvite {
    CreateInvite {
        label: InviteLabel::try_from("phone").expect("label"),
        ttl: InviteTtl::try_from(Duration::from_secs(600)).expect("ttl"),
    }
}

fn name(text: &str) -> DeviceName {
    DeviceName::try_from(text).expect("name")
}

/// Pairs a device whose static key is `[byte; 32]` through a local invite.
async fn pair(runtime: &MasterRuntime, byte: u8) -> DeviceId {
    let invite = runtime
        .create_invite(invite_command(), Actor::Master, None)
        .await
        .expect("invite")
        .value;
    let request = PairRequest {
        invite_id: invite.invite.parts().invite_id,
        code: invite.code.expect("code"),
        device: NewDevice {
            static_pub: DeviceStaticPub::from_bytes([byte; 32]),
            name: name("laptop"),
            kind: DeviceKind::Cli,
        },
    };
    match runtime.redeem_invite(request).await.expect("redeem") {
        PairOutcome::Paired(device) => device.parts().device_id,
        PairOutcome::Rejected(rejection) => panic!("pairing rejected: {rejection:?}"),
    }
}

fn catalog_kind(error: &Error) -> Option<catalog::ErrorKind> {
    match error.kind() {
        ErrorKind::Catalog { kind } => Some(kind.clone()),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_last_device_is_not_remotely_revocable_even_by_itself() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let only = pair(&runtime, 1).await;
    let error = runtime
        .revoke_device(only, Actor::Device(only), key())
        .await
        .expect_err("last device");
    assert_eq!(
        catalog_kind(&error),
        Some(catalog::ErrorKind::PreconditionFailed {
            reason: Precondition::LastDevice
        })
    );
    runtime
        .authorize_device(DeviceStaticPub::from_bytes([1; 32]))
        .await
        .expect("still authorized");
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn revoking_another_device_is_attributed_refused_at_authorization_and_replays() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let admin = pair(&runtime, 1).await;
    let other = pair(&runtime, 2).await;
    let request_key = key();
    let first = runtime
        .revoke_device(other, Actor::Device(admin), request_key)
        .await
        .expect("revoke");
    assert!(!first.replayed);
    let revocation = first.value.parts().revocation.expect("revoked");
    assert_eq!(revocation.by, Actor::Device(admin));
    let error = runtime
        .authorize_device(DeviceStaticPub::from_bytes([2; 32]))
        .await
        .expect_err("revoked");
    assert_eq!(
        catalog_kind(&error),
        Some(catalog::ErrorKind::DeviceRevoked)
    );
    let again = runtime
        .revoke_device(other, Actor::Device(admin), request_key)
        .await
        .expect("replay");
    assert!(again.replayed);
    assert_eq!(again.value.parts().revocation, Some(revocation));
    let conflict = runtime
        .revoke_device(admin, Actor::Device(admin), request_key)
        .await
        .expect_err("another command under the same key");
    assert_eq!(
        catalog_kind(&conflict),
        Some(catalog::ErrorKind::IdempotencyConflict)
    );
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_may_revoke_itself_while_another_remains() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let first = pair(&runtime, 1).await;
    let second = pair(&runtime, 2).await;
    let revoked = runtime
        .revoke_device(first, Actor::Device(first), key())
        .await
        .expect("self revoke");
    assert!(revoked.value.is_revoked());
    let error = runtime
        .revoke_device(second, Actor::Device(second), key())
        .await
        .expect_err("now the last device");
    assert_eq!(
        catalog_kind(&error),
        Some(catalog::ErrorKind::PreconditionFailed {
            reason: Precondition::LastDevice
        })
    );
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn revoking_an_unknown_device_is_not_found() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let admin = pair(&runtime, 1).await;
    pair(&runtime, 2).await;
    let unknown = DeviceStaticPub::from_bytes([9; 32]).device_id();
    let error = runtime
        .revoke_device(unknown, Actor::Device(admin), key())
        .await
        .expect_err("unknown");
    assert!(matches!(
        catalog_kind(&error),
        Some(catalog::ErrorKind::NotFound { .. })
    ));
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_local_master_revokes_the_last_device_once() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let only = pair(&runtime, 1).await;
    let LocalRevocation::Revoked(revoked) = runtime
        .revoke_device_locally(only)
        .await
        .expect("local revoke")
    else {
        panic!("not revoked now");
    };
    let revocation = revoked.parts().revocation.expect("revoked");
    assert_eq!(revocation.by, Actor::Master);
    let error = runtime
        .authorize_device(DeviceStaticPub::from_bytes([1; 32]))
        .await
        .expect_err("revoked");
    assert_eq!(
        catalog_kind(&error),
        Some(catalog::ErrorKind::DeviceRevoked)
    );
    let LocalRevocation::AlreadyRevoked(again) =
        runtime.revoke_device_locally(only).await.expect("repeat")
    else {
        panic!("revoked twice");
    };
    assert_eq!(again.parts().revocation, Some(revocation));
    let unknown = DeviceStaticPub::from_bytes([9; 32]).device_id();
    let missing = runtime
        .revoke_device_locally(unknown)
        .await
        .expect_err("unknown");
    assert!(matches!(
        catalog_kind(&missing),
        Some(catalog::ErrorKind::NotFound { .. })
    ));
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn renaming_a_device_replays_and_refuses_another_name_under_the_same_key() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let device = pair(&runtime, 1).await;
    let request_key = key();
    let renamed = runtime
        .rename_device(device, name("desk"), Actor::Device(device), request_key)
        .await
        .expect("rename");
    assert_eq!(renamed.value.parts().name.as_str(), "desk");
    let again = runtime
        .rename_device(device, name("desk"), Actor::Device(device), request_key)
        .await
        .expect("replay");
    assert!(again.replayed);
    let conflict = runtime
        .rename_device(device, name("other"), Actor::Device(device), request_key)
        .await
        .expect_err("conflict");
    assert_eq!(
        catalog_kind(&conflict),
        Some(catalog::ErrorKind::IdempotencyConflict)
    );
    let unknown = DeviceStaticPub::from_bytes([9; 32]).device_id();
    let missing = runtime
        .rename_device(unknown, name("x"), Actor::Device(device), key())
        .await
        .expect_err("unknown");
    assert!(matches!(
        catalog_kind(&missing),
        Some(catalog::ErrorKind::NotFound { .. })
    ));
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revoked_invite_rejects_pairing_and_stops_replaying_its_code() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let device = Actor::Device(pair(&runtime, 1).await);
    let create_key = key();
    let created = runtime
        .create_invite(invite_command(), device, Some(create_key))
        .await
        .expect("invite")
        .value;
    let invite_id = created.invite.parts().invite_id;
    let listed = runtime
        .list_invites(PageLimit::try_from(64).expect("limit"))
        .await
        .expect("list");
    assert!(
        listed
            .iter()
            .any(|invite| invite.parts().invite_id == invite_id)
    );
    let revoke_key = key();
    let revoked = runtime
        .revoke_invite(invite_id, device, revoke_key)
        .await
        .expect("revoke");
    assert_eq!(revoked.value.parts().state, InviteState::Cancelled);
    let again = runtime
        .revoke_invite(invite_id, device, revoke_key)
        .await
        .expect("replay");
    assert!(again.replayed);
    let replay = runtime
        .create_invite(invite_command(), device, Some(create_key))
        .await
        .expect("create replay");
    assert!(replay.value.code.is_none());
    let request = PairRequest {
        invite_id,
        code: created.code.expect("code"),
        device: NewDevice {
            static_pub: DeviceStaticPub::from_bytes([3; 32]),
            name: name("phone"),
            kind: DeviceKind::Mobile,
        },
    };
    assert_eq!(
        runtime.redeem_invite(request).await.expect("redeem"),
        PairOutcome::Rejected(InviteRejection::Cancelled)
    );
    let missing = runtime
        .revoke_invite(InviteId::from_bytes([7; 16]), device, key())
        .await
        .expect_err("unknown");
    assert!(matches!(
        catalog_kind(&missing),
        Some(catalog::ErrorKind::NotFound { .. })
    ));
    shutdown(runtime).await;
}
