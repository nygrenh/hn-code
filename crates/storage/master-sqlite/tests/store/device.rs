//! Devices: fingerprint validation, revocation and throttled bookkeeping.
use catalog::{
    Actor, CatalogEntity, DeviceName, ErrorKind, MasterStore, Precondition, RenameDevice,
    Revocation, RevokeDevice, RevokeOrigin,
};
use id_base::DeviceId;

use crate::support::{Fixture, at, kind_of, limit};

fn revoke(device: DeviceId, offset: i64, origin: RevokeOrigin) -> RevokeDevice {
    RevokeDevice {
        device_id: device,
        by: Actor::Master,
        at: at(offset),
        origin,
    }
}

#[tokio::test]
async fn a_row_whose_id_is_not_the_key_fingerprint_is_corrupt() {
    let fixture = Fixture::new().await;
    let device = fixture.device(1).await;
    let raw = fixture.raw().await;
    sqlx::query!("UPDATE devices SET static_pub = zeroblob(32)")
        .execute(raw.pool())
        .await
        .expect("tamper");
    let corrupt = ErrorKind::Corrupt {
        entity: CatalogEntity::Device,
        detail: "device id does not match the static key fingerprint",
    };
    assert_eq!(
        kind_of(fixture.store.get_device(device.parts().device_id).await),
        corrupt
    );
    assert_eq!(kind_of(fixture.store.list_devices(limit(8)).await), corrupt);
}

#[tokio::test]
async fn a_revoked_device_stays_listed_and_is_refused() {
    let fixture = Fixture::new().await;
    let device = fixture.device(1).await;
    fixture.device(2).await;
    let id = device.parts().device_id;
    let revoked = fixture
        .store
        .revoke_device(revoke(id, 100, RevokeOrigin::Remote), Some(fixture.write()))
        .await
        .expect("revoke");
    assert!(revoked.parts().change_seq > device.parts().change_seq);

    let stored = fixture.store.get_device(id).await.expect("get");
    assert_eq!(stored, revoked);
    assert_eq!(
        kind_of(stored.ensure_authorized()),
        ErrorKind::DeviceRevoked
    );
    let listed = fixture.store.list_devices(limit(8)).await.expect("list");
    assert_eq!(listed.len(), 2);
    assert!(listed.contains(&stored));
}

#[tokio::test]
async fn repeating_a_revoke_keeps_the_first_attribution() {
    let fixture = Fixture::new().await;
    let id = fixture.device(1).await.parts().device_id;
    let first = fixture
        .store
        .revoke_device(revoke(id, 100, RevokeOrigin::LocalCli), None)
        .await
        .expect("revoke");
    let again = fixture
        .store
        .revoke_device(revoke(id, 200, RevokeOrigin::Remote), None)
        .await
        .expect("repeat");
    assert_eq!(again, first);
    assert_eq!(
        again.parts().revocation,
        Some(Revocation {
            at: at(100),
            by: Actor::Master
        })
    );
}

#[tokio::test]
async fn only_the_local_cli_may_revoke_the_last_active_device() {
    let fixture = Fixture::new().await;
    let id = fixture.device(1).await.parts().device_id;
    let write = fixture.write();
    assert_eq!(
        kind_of(
            fixture
                .store
                .revoke_device(revoke(id, 100, RevokeOrigin::Remote), Some(write.clone()))
                .await
        ),
        ErrorKind::PreconditionFailed {
            reason: Precondition::LastDevice
        }
    );
    assert!(
        fixture
            .store
            .idempotency_lookup(write.claim.reference)
            .await
            .expect("lookup")
            .is_none(),
        "the refusal rolled the record back"
    );
    let revoked = fixture
        .store
        .revoke_device(revoke(id, 100, RevokeOrigin::LocalCli), None)
        .await
        .expect("local revoke");
    assert!(revoked.is_revoked());
}

#[tokio::test]
async fn rename_and_last_seen_persist_and_missing_devices_are_not_found() {
    let fixture = Fixture::new().await;
    let device = fixture.device(1).await;
    let id = device.parts().device_id;
    let renamed = fixture
        .store
        .rename_device(
            RenameDevice {
                device_id: id,
                name: DeviceName::try_from("laptop").expect("name"),
            },
            fixture.write(),
        )
        .await
        .expect("rename");
    assert_eq!(renamed.parts().name.as_str(), "laptop");
    assert!(renamed.parts().change_seq > device.parts().change_seq);

    fixture
        .store
        .touch_device_last_seen(id, at(500))
        .await
        .expect("touch");
    let touched = fixture.store.get_device(id).await.expect("get");
    assert_eq!(touched.parts().last_seen_at, Some(at(500)));
    assert_eq!(touched.parts().name.as_str(), "laptop");

    let missing = DeviceId::from_bytes([200; 32]);
    let not_found = ErrorKind::NotFound {
        entity: CatalogEntity::Device,
    };
    assert_eq!(kind_of(fixture.store.get_device(missing).await), not_found);
    assert_eq!(
        kind_of(fixture.store.touch_device_last_seen(missing, at(1)).await),
        not_found
    );
    assert_eq!(
        kind_of(
            fixture
                .store
                .revoke_device(revoke(missing, 1, RevokeOrigin::LocalCli), None)
                .await
        ),
        not_found
    );
}

#[tokio::test]
async fn devices_list_by_pairing_time() {
    let fixture = Fixture::new().await;
    fixture.device(2).await;
    fixture.device(1).await;
    let listed = fixture.store.list_devices(limit(8)).await.expect("list");
    let times: Vec<_> = listed
        .iter()
        .map(|device| device.parts().paired_at)
        .collect();
    assert_eq!(times, [at(1), at(2)]);
    assert_eq!(
        fixture
            .store
            .list_devices(limit(1))
            .await
            .expect("list")
            .len(),
        1
    );
}
