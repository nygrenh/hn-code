//! Device and master fingerprint checks and device rules.
use std::time::Duration;

use hn_code_catalog::{
    Actor, CatalogEntity, ChangeSeq, Device, DeviceKind, DeviceName, DeviceParts, DeviceStaticPub,
    ErrorKind, KeyStoreBackend, LAST_SEEN_WRITE_INTERVAL, MasterDisplayName, MasterMetadata,
    MasterParts, Precondition, Revocation, RevokeOrigin,
    re_exports::{DeviceId, MasterId, Timestamp},
};

const KEY: [u8; 32] = [7; 32];

fn at(millis: i64) -> Timestamp {
    Timestamp::from_unix_millis(millis).expect("timestamp")
}

fn device_parts() -> DeviceParts {
    let static_pub = DeviceStaticPub::from_bytes(KEY);
    DeviceParts {
        device_id: static_pub.device_id(),
        static_pub,
        name: DeviceName::try_from("laptop").expect("name"),
        kind: DeviceKind::Cli,
        paired_at: at(1),
        paired_via_invite: None,
        last_seen_at: None,
        revocation: None,
        change_seq: ChangeSeq::MIN,
    }
}

fn revoked_parts() -> DeviceParts {
    DeviceParts {
        revocation: Some(Revocation {
            at: at(2),
            by: Actor::Master,
        }),
        ..device_parts()
    }
}

fn master_parts() -> MasterParts {
    MasterParts {
        master_id: MasterId::from_static_pub(&KEY),
        static_pub: KEY,
        key_store_backend: KeyStoreBackend::File,
        display_name: MasterDisplayName::try_from("home").expect("name"),
        created_at: at(1),
        boot_epoch: hn_code_catalog::BootEpoch::MIN,
        tombstone_floor: hn_code_catalog::TombstoneFloor::MIN,
        defaults: hn_code_catalog::SessionDefaults::initial(),
        title_profile: None,
    }
}

#[test]
fn device_with_matching_fingerprint_is_accepted() {
    let device = Device::from_parts(device_parts()).expect("valid device");
    assert_eq!(
        device.parts().device_id,
        DeviceId::from_static_pub(&KEY),
        "the id must be the key fingerprint"
    );
}

#[test]
fn device_fingerprint_mismatch_is_corrupt() {
    let parts = DeviceParts {
        device_id: DeviceId::from_static_pub(&[8; 32]),
        ..device_parts()
    };
    let error = Device::from_parts(parts).expect_err("mismatched fingerprint");
    assert!(matches!(
        error.kind(),
        ErrorKind::Corrupt {
            entity: CatalogEntity::Device,
            ..
        }
    ));
}

#[test]
fn device_id_of_a_master_tag_does_not_validate_as_device() {
    let parts = DeviceParts {
        device_id: DeviceId::from_bytes(MasterId::from_static_pub(&KEY).into_bytes()),
        ..device_parts()
    };
    Device::from_parts(parts).expect_err("master tag fingerprint is not a device id");
}

#[test]
fn revoked_device_is_kept_and_refused() {
    let device = Device::from_parts(revoked_parts()).expect("revoked row stays readable");
    assert!(device.is_revoked());
    assert_eq!(
        device.ensure_authorized().expect_err("refused").kind(),
        ErrorKind::DeviceRevoked
    );
    Device::from_parts(device_parts())
        .expect("device")
        .ensure_authorized()
        .expect("active device is authorized");
}

#[test]
fn last_device_cannot_be_revoked_remotely() {
    let device = Device::from_parts(device_parts()).expect("device");
    assert_eq!(
        device
            .ensure_revocable(1, RevokeOrigin::Remote)
            .expect_err("last device")
            .kind(),
        ErrorKind::PreconditionFailed {
            reason: Precondition::LastDevice
        }
    );
    device
        .ensure_revocable(1, RevokeOrigin::LocalCli)
        .expect("the local cli may revoke the last device");
    device
        .ensure_revocable(2, RevokeOrigin::Remote)
        .expect("another device remains");
}

#[test]
fn revoking_an_already_revoked_device_is_allowed_even_when_it_is_counted_last() {
    let device = Device::from_parts(revoked_parts()).expect("device");
    device
        .ensure_revocable(1, RevokeOrigin::Remote)
        .expect("revoke is a no-op");
}

#[test]
fn last_seen_write_is_throttled() {
    let never_seen = Device::from_parts(device_parts()).expect("device");
    assert!(never_seen.last_seen_due(at(0)));

    let seen = Device::from_parts(DeviceParts {
        last_seen_at: Some(at(1_000)),
        ..device_parts()
    })
    .expect("device");
    let interval = i64::try_from(LAST_SEEN_WRITE_INTERVAL.as_millis()).expect("millis");
    assert!(!seen.last_seen_due(at(1_000 + interval - 1)));
    assert!(seen.last_seen_due(at(1_000 + interval)));
    assert!(
        !seen.last_seen_due(at(0)),
        "a clock step back writes nothing"
    );
    assert_eq!(LAST_SEEN_WRITE_INTERVAL, Duration::from_secs(300));
}

#[test]
fn master_id_mismatch_is_corrupt() {
    let parts = MasterParts {
        master_id: MasterId::from_static_pub(&[8; 32]),
        ..master_parts()
    };
    let error = MasterMetadata::from_parts(parts).expect_err("mismatched id");
    assert!(matches!(
        error.kind(),
        ErrorKind::Corrupt {
            entity: CatalogEntity::Master,
            ..
        }
    ));
}

#[test]
fn key_store_key_not_matching_the_master_refuses_start() {
    let master = MasterMetadata::from_parts(master_parts()).expect("master");
    master.ensure_identity(&KEY).expect("own key");
    assert_eq!(
        master
            .ensure_identity(&[8; 32])
            .expect_err("foreign key")
            .kind(),
        ErrorKind::IdentityMismatch
    );
}
