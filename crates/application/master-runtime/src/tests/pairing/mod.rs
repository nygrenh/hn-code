//! Invites and the device registry: redeem success, wrong code, expiry, admission.
use crate::prelude::*;

use std::time::Duration;

use catalog::{
    Actor, DeviceKind, DeviceName, DeviceStaticPub, InviteCode, InviteLabel, InviteRejection,
    InviteTtl, NewDevice,
};

use super::fixtures::{Env, key, shutdown};
use crate::{
    CreateInvite, InviteCreated, MasterRuntime, PairOutcome, PairRequest, pairing, startup::now,
};

fn invite_command() -> CreateInvite {
    CreateInvite {
        label: InviteLabel::try_from("laptop").expect("label"),
        ttl: InviteTtl::try_from(Duration::from_secs(600)).expect("ttl"),
    }
}

fn new_device(byte: u8) -> NewDevice {
    NewDevice {
        static_pub: DeviceStaticPub::from_bytes([byte; 32]),
        name: DeviceName::try_from("laptop").expect("name"),
        kind: DeviceKind::Cli,
    }
}

async fn local_invite(runtime: &MasterRuntime) -> InviteCreated {
    runtime
        .create_invite(invite_command(), Actor::Master, None)
        .await
        .expect("invite")
        .value
}

fn pair(invite: &InviteCreated, code: InviteCode, byte: u8) -> PairRequest {
    PairRequest {
        invite_id: invite.invite.parts().invite_id,
        code,
        device: new_device(byte),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn redeeming_with_the_right_code_pairs_and_admits_the_device() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let invite = local_invite(&runtime).await;
    assert_eq!(invite.master_id, runtime.master_id());
    let code = invite.code.clone().expect("code shown once");
    assert!(!format!("{invite:?}").contains(&format!("{:?}", code.as_bytes())));
    let outcome = runtime
        .redeem_invite(pair(&invite, code.clone(), 3))
        .await
        .expect("redeem");
    let PairOutcome::Paired(device) = outcome else {
        panic!("expected a pairing, got {outcome:?}");
    };
    let admitted = runtime
        .authorize_device(DeviceStaticPub::from_bytes([3; 32]))
        .await
        .expect("admitted");
    assert_eq!(admitted.parts().device_id, device.parts().device_id);
    let reused = runtime
        .redeem_invite(pair(&invite, code, 4))
        .await
        .expect("redeem");
    assert_eq!(reused, PairOutcome::Rejected(InviteRejection::Used));
    let unknown = runtime
        .authorize_device(DeviceStaticPub::from_bytes([5; 32]))
        .await
        .expect_err("unknown key");
    assert!(matches!(
        unknown.kind(),
        ErrorKind::Catalog {
            kind: catalog::ErrorKind::NotFound { .. }
        }
    ));
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_code_is_rejected_and_burns_an_attempt() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let invite = local_invite(&runtime).await;
    let wrong = InviteCode::from_bytes([0; 16]);
    let outcome = runtime
        .redeem_invite(pair(&invite, wrong, 3))
        .await
        .expect("redeem");
    assert_eq!(outcome, PairOutcome::Rejected(InviteRejection::WrongCode));
    let stored = runtime
        .shared()
        .store()
        .get_invite(invite.invite.parts().invite_id)
        .await
        .expect("invite");
    assert_eq!(
        stored.parts().attempts_left.get(),
        invite.invite.parts().attempts_left.get() - 1
    );
    let error = runtime
        .authorize_device(DeviceStaticPub::from_bytes([3; 32]))
        .await
        .expect_err("not paired");
    assert!(matches!(error.kind(), ErrorKind::Catalog { .. }));
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_invite_is_rejected() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let invite = local_invite(&runtime).await;
    let code = invite.code.clone().expect("code");
    let later = now()
        .expect("clock")
        .checked_add(Duration::from_secs(16 * 60))
        .expect("later");
    let outcome = pairing::redeem_invite(runtime.shared(), pair(&invite, code, 3), later)
        .await
        .expect("redeem");
    assert_eq!(outcome, PairOutcome::Rejected(InviteRejection::Expired));
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_invite_replays_its_code_while_unused_and_not_after_use() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let invite = local_invite(&runtime).await;
    let code = invite.code.clone().expect("code");
    let PairOutcome::Paired(paired) = runtime
        .redeem_invite(pair(&invite, code, 8))
        .await
        .expect("pair")
    else {
        panic!("expected a pairing");
    };
    let device = Actor::Device(paired.parts().device_id);
    let key = key();
    let first = runtime
        .create_invite(invite_command(), device, Some(key))
        .await
        .expect("invite");
    let first_code = first.value.code.clone().expect("first run has a code");
    let again = runtime
        .create_invite(invite_command(), device, Some(key))
        .await
        .expect("replay");
    assert!(again.replayed);
    assert_eq!(again.value.invite, first.value.invite);
    let replayed_code = again
        .value
        .code
        .clone()
        .expect("open invite replays its code");
    assert_eq!(replayed_code.as_bytes(), first_code.as_bytes());
    let outcome = runtime
        .redeem_invite(pair(&first.value, first_code, 9))
        .await
        .expect("redeem");
    assert!(matches!(outcome, PairOutcome::Paired(_)));
    let used = runtime
        .create_invite(invite_command(), device, Some(key))
        .await
        .expect("replay after use");
    assert!(used.replayed);
    assert!(used.value.code.is_none(), "a used invite replays no code");
    shutdown(runtime).await;
}
