//! Invite validity, expiry, single use, attempt limit and redaction.
use std::time::Duration;

use hn_code_catalog::{
    Actor, CatalogEntity, CatalogLimit, CommandDigest, ErrorKind, INVITE_MAX_ATTEMPTS,
    INVITE_MAX_OPEN, INVITE_RETENTION, Invite, InviteAttempts, InviteCode, InviteCodeHash,
    InviteCodeSalt, InviteLabel, InviteParts, InviteRejection, InviteState, InviteStatus,
    InviteTtl, NewInvite, ensure_invite_capacity,
    re_exports::{DeviceId, InviteId, Timestamp},
};

const CREATED_MS: i64 = 1_000_000;
const TTL_MS: i64 = 600_000;

fn at(millis: i64) -> Timestamp {
    Timestamp::from_unix_millis(millis).expect("timestamp")
}

fn good() -> InviteCodeHash {
    InviteCodeHash::from_bytes([0xaa; 32])
}

fn bad() -> InviteCodeHash {
    InviteCodeHash::from_bytes([0xbb; 32])
}

fn device() -> DeviceId {
    DeviceId::from_static_pub(&[1; 32])
}

fn new_invite() -> NewInvite {
    NewInvite {
        invite_id: InviteId::from_bytes([1; 16]),
        salt: InviteCodeSalt::from_bytes([0xcc; 16]),
        code_hash: good(),
        label: InviteLabel::try_from("laptop").expect("label"),
        created_by: Actor::Master,
        created_at: at(CREATED_MS),
        ttl: InviteTtl::try_from(Duration::from_millis(600_000)).expect("ttl"),
    }
}

fn invite() -> Invite {
    Invite::create(new_invite()).expect("invite")
}

fn during() -> Timestamp {
    at(CREATED_MS + 1)
}

fn parts() -> InviteParts {
    invite().into_parts()
}

fn assert_corrupt(parts: InviteParts) {
    let error = Invite::from_parts(parts).expect_err("invalid stored invite");
    assert!(matches!(
        error.kind(),
        ErrorKind::Corrupt {
            entity: CatalogEntity::Invite,
            ..
        }
    ));
}

#[test]
fn new_invite_is_open_with_full_attempts_and_derived_expiry() {
    let invite = invite();
    assert_eq!(invite.status(during()), InviteStatus::Open);
    assert_eq!(invite.parts().expires_at, at(CREATED_MS + TTL_MS));
    assert_eq!(invite.parts().attempts_left.get(), INVITE_MAX_ATTEMPTS);
}

#[test]
fn correct_code_marks_invite_used_and_attributed() {
    let mut invite = invite();
    invite.redeem(&good(), device(), during()).expect("paired");
    assert_eq!(
        invite.parts().state,
        InviteState::Used {
            at: during(),
            device: device()
        }
    );
    assert_eq!(invite.status(during()), InviteStatus::Used);
}

#[test]
fn expiry_is_time_derived_and_inclusive_of_the_expiry_instant() {
    let mut invite = invite();
    let last_valid = at(CREATED_MS + TTL_MS - 1);
    let expiry = at(CREATED_MS + TTL_MS);
    assert_eq!(invite.status(last_valid), InviteStatus::Open);
    assert_eq!(invite.status(expiry), InviteStatus::Expired);
    assert_eq!(invite.parts().state, InviteState::Open, "never stored");
    assert_eq!(
        invite.redeem(&good(), device(), expiry),
        Err(InviteRejection::Expired)
    );
}

#[test]
fn expired_invite_burns_no_attempt_on_a_wrong_code() {
    let mut invite = invite();
    let expiry = at(CREATED_MS + TTL_MS);
    assert_eq!(
        invite.redeem(&bad(), device(), expiry),
        Err(InviteRejection::Expired)
    );
    assert_eq!(invite.parts().attempts_left, InviteAttempts::FULL);
}

#[test]
fn used_invite_rejects_the_correct_code_again() {
    let mut invite = invite();
    invite.redeem(&good(), device(), during()).expect("paired");
    let after_use = invite.clone();
    assert_eq!(
        invite.redeem(&good(), DeviceId::from_static_pub(&[2; 32]), during()),
        Err(InviteRejection::Used)
    );
    assert_eq!(invite, after_use, "a second redeem changes nothing");
}

#[test]
fn concurrent_redeems_serialized_by_the_store_yield_one_winner() {
    let stored = invite();
    let mut first = stored.clone();
    first.redeem(&good(), device(), during()).expect("winner");
    let mut second = first.clone();
    assert_eq!(
        second.redeem(&good(), DeviceId::from_static_pub(&[2; 32]), during()),
        Err(InviteRejection::Used)
    );
}

#[test]
fn wrong_code_burns_one_attempt_and_stays_open_until_the_limit() {
    let mut invite = invite();
    for expected_left in (1..INVITE_MAX_ATTEMPTS).rev() {
        assert_eq!(
            invite.redeem(&bad(), device(), during()),
            Err(InviteRejection::WrongCode)
        );
        assert_eq!(invite.parts().attempts_left.get(), expected_left);
        assert_eq!(invite.status(during()), InviteStatus::Open);
    }
}

#[test]
fn invite_is_exhausted_after_the_wrong_code_limit_and_refuses_the_correct_code() {
    let mut invite = invite();
    for _ in 0..INVITE_MAX_ATTEMPTS {
        assert_eq!(
            invite.redeem(&bad(), device(), during()),
            Err(InviteRejection::WrongCode)
        );
    }
    assert_eq!(invite.parts().state, InviteState::Exhausted);
    assert_eq!(invite.parts().attempts_left.get(), 0);
    assert_eq!(
        invite.redeem(&good(), device(), during()),
        Err(InviteRejection::Exhausted)
    );
}

#[test]
fn correct_code_on_the_last_attempt_still_pairs() {
    let mut invite = invite();
    for _ in 1..INVITE_MAX_ATTEMPTS {
        assert_eq!(
            invite.redeem(&bad(), device(), during()),
            Err(InviteRejection::WrongCode)
        );
    }
    invite.redeem(&good(), device(), during()).expect("paired");
}

#[test]
fn cancel_applies_only_to_a_redeemable_invite() {
    let mut open = invite();
    open.cancel(during());
    assert_eq!(open.parts().state, InviteState::Cancelled);
    assert_eq!(
        open.redeem(&good(), device(), during()),
        Err(InviteRejection::Cancelled)
    );

    let mut used = invite();
    used.redeem(&good(), device(), during()).expect("paired");
    let before = used.clone();
    used.cancel(during());
    assert_eq!(used, before, "cancelling a used invite is a no-op");

    let mut expired = invite();
    expired.cancel(at(CREATED_MS + TTL_MS));
    assert_eq!(
        expired.parts().state,
        InviteState::Open,
        "no-op once expired"
    );
}

#[test]
fn open_invite_capacity_is_bounded() {
    ensure_invite_capacity(INVITE_MAX_OPEN - 1).expect("room for one more");
    assert_eq!(
        ensure_invite_capacity(INVITE_MAX_OPEN)
            .expect_err("full")
            .kind(),
        ErrorKind::LimitExceeded {
            limit: CatalogLimit::Invites
        }
    );
}

#[test]
fn stored_invite_validation_rejects_each_violated_check() {
    assert_corrupt(InviteParts {
        expires_at: at(CREATED_MS),
        ..parts()
    });
    assert_corrupt(InviteParts {
        expires_at: at(CREATED_MS + 900_001),
        ..parts()
    });
    assert_corrupt(InviteParts {
        state: InviteState::Exhausted,
        ..parts()
    });
    assert_corrupt(InviteParts {
        attempts_left: InviteAttempts::try_from(0_u8).expect("attempts"),
        ..parts()
    });
    Invite::from_parts(InviteParts {
        expires_at: at(CREATED_MS + 900_000),
        ..parts()
    })
    .expect("the full window is valid");
}

#[test]
fn retention_keeps_used_invites_and_prunes_dead_ones_after_the_window() {
    let retention = i64::try_from(INVITE_RETENTION.as_millis()).expect("millis");
    let prunable_at = at(CREATED_MS + TTL_MS + retention);

    let mut used = invite();
    used.redeem(&good(), device(), during()).expect("paired");
    assert!(
        !used.is_prunable(prunable_at),
        "used stays for device audit"
    );

    let mut cancelled = invite();
    cancelled.cancel(during());
    assert!(cancelled.is_prunable(prunable_at));
    assert!(!cancelled.is_prunable(at(CREATED_MS + TTL_MS + retention - 1)));

    assert!(invite().is_prunable(prunable_at), "expired open invite");
    assert!(!invite().is_prunable(during()), "live open invite");
}

#[test]
fn debug_redacts_codes_salts_and_hashes() {
    // 0xAB in decimal and hex, the forms a derived Debug or hex dump would print.
    let code = format!("{:?}", InviteCode::from_bytes([0xab; 16]));
    let salt = format!("{:?}", InviteCodeSalt::from_bytes([0xab; 16]));
    let hash = format!("{:?}", InviteCodeHash::from_bytes([0xab; 32]));
    let digest = format!("{:?}", CommandDigest::from_bytes([0xab; 32]));
    for (output, name) in [
        (&code, "InviteCode"),
        (&salt, "InviteCodeSalt"),
        (&hash, "InviteCodeHash"),
        (&digest, "CommandDigest"),
    ] {
        assert_eq!(*output, format!("{name}(<redacted>)"));
    }
}

#[test]
fn invite_debug_never_contains_salt_or_hash_bytes() {
    let mut parts = parts();
    parts.salt = InviteCodeSalt::from_bytes([0xab; 16]);
    parts.code_hash = InviteCodeHash::from_bytes([0xab; 32]);
    let invite = Invite::from_parts(parts).expect("invite");
    let new = NewInvite {
        salt: InviteCodeSalt::from_bytes([0xab; 16]),
        code_hash: InviteCodeHash::from_bytes([0xab; 32]),
        ..new_invite()
    };
    for output in [format!("{invite:?}"), format!("{new:?}")] {
        assert!(output.contains("<redacted>"), "{output}");
        assert!(!output.contains("171"), "{output}");
        assert!(!output.to_lowercase().contains("abab"), "{output}");
    }
}

#[test]
fn hash_equality_compares_every_byte() {
    let mut last_differs = [0xaa; 32];
    last_differs[31] = 0xab;
    assert_ne!(good(), InviteCodeHash::from_bytes(last_differs));
    assert_eq!(good(), InviteCodeHash::from_bytes([0xaa; 32]));
}
