//! Invites: every redeem outcome, capacity, concurrency and code secrecy.
use std::time::Duration;

use catalog::{
    CancelInvite, CatalogEntity, CatalogLimit, ErrorKind, INVITE_MAX_OPEN, InviteRejection,
    InviteState, InviteStatus, MasterStore, RedeemOutcome,
};
use hn_code_master_sqlite::SqliteMasterStore;
use storage_base::OpenMode;
use tokio::{task::JoinSet, time::timeout};

use crate::support::{
    Fixture, NOW, at, hash, invite_id, kind_of, limit, new_invite, new_master, outcome, redeem,
};

const JOIN_DEADLINE: Duration = Duration::from_secs(30);
const TTL_MILLIS: i64 = 600_000;

fn rejected(outcome: RedeemOutcome) -> InviteRejection {
    match outcome {
        RedeemOutcome::Rejected(rejection) => rejection,
        RedeemOutcome::Paired(device) => panic!("unexpectedly paired {device:?}"),
    }
}

async fn create(fixture: &Fixture, n: u8) {
    fixture
        .store
        .create_invite(new_invite(n, NOW), None)
        .await
        .expect("create invite");
}

#[tokio::test]
async fn a_correct_code_pairs_the_device_and_uses_the_invite() {
    let fixture = Fixture::new().await;
    create(&fixture, 1).await;
    let RedeemOutcome::Paired(device) = fixture
        .store
        .redeem_invite(redeem(1, hash(1), 10))
        .await
        .expect("redeem")
    else {
        panic!("expected a pairing");
    };
    assert_eq!(device.parts().paired_via_invite, Some(invite_id(1)));
    assert_eq!(
        fixture
            .store
            .get_device(device.parts().device_id)
            .await
            .expect("get"),
        device
    );
    let invite = fixture.store.get_invite(invite_id(1)).await.expect("get");
    assert_eq!(
        invite.parts().state,
        InviteState::Used {
            at: at(10),
            device: device.parts().device_id
        }
    );
}

#[tokio::test]
async fn a_used_invite_is_rejected_and_unchanged() {
    let fixture = Fixture::new().await;
    create(&fixture, 1).await;
    fixture
        .store
        .redeem_invite(redeem(1, hash(1), 10))
        .await
        .expect("redeem");
    let used = fixture.store.get_invite(invite_id(1)).await.expect("get");
    let again = fixture
        .store
        .redeem_invite(redeem(1, hash(1), 11))
        .await
        .expect("redeem");
    assert_eq!(rejected(again), InviteRejection::Used);
    assert_eq!(
        fixture.store.get_invite(invite_id(1)).await.expect("get"),
        used
    );
}

#[tokio::test]
async fn an_expired_invite_is_rejected_without_burning_an_attempt() {
    let fixture = Fixture::new().await;
    create(&fixture, 1).await;
    let mut command = redeem(1, hash(1), 10);
    command.at = at(TTL_MILLIS);
    let outcome = fixture.store.redeem_invite(command).await.expect("redeem");
    assert_eq!(rejected(outcome), InviteRejection::Expired);
    let invite = fixture.store.get_invite(invite_id(1)).await.expect("get");
    assert_eq!(invite.parts().attempts_left.get(), 5);
    assert_eq!(invite.status(at(TTL_MILLIS)), InviteStatus::Expired);
    assert_eq!(invite.status(at(TTL_MILLIS - 1)), InviteStatus::Open);
}

#[tokio::test]
async fn five_wrong_codes_durably_exhaust_the_invite() {
    let fixture = Fixture::new().await;
    create(&fixture, 1).await;
    for left in (0..5_u8).rev() {
        let outcome = fixture
            .store
            .redeem_invite(redeem(1, hash(200), 10))
            .await
            .expect("redeem");
        assert_eq!(rejected(outcome), InviteRejection::WrongCode);
        let invite = fixture.store.get_invite(invite_id(1)).await.expect("get");
        assert_eq!(invite.parts().attempts_left.get(), left);
    }
    let invite = fixture.store.get_invite(invite_id(1)).await.expect("get");
    assert_eq!(invite.parts().state, InviteState::Exhausted);
    let correct_now = fixture
        .store
        .redeem_invite(redeem(1, hash(1), 11))
        .await
        .expect("redeem");
    assert_eq!(rejected(correct_now), InviteRejection::Exhausted);
    assert!(
        fixture
            .store
            .list_devices(limit(8))
            .await
            .expect("list")
            .is_empty()
    );
}

#[tokio::test]
async fn a_known_key_conflicts_and_burns_nothing() {
    let fixture = Fixture::new().await;
    create(&fixture, 1).await;
    create(&fixture, 2).await;
    fixture
        .store
        .redeem_invite(redeem(1, hash(1), 10))
        .await
        .expect("redeem");
    let head = fixture.head().await;
    assert_eq!(
        kind_of(fixture.store.redeem_invite(redeem(2, hash(2), 10)).await),
        ErrorKind::Conflict {
            entity: CatalogEntity::Device,
            field: "static_pub"
        }
    );
    assert_eq!(fixture.head().await, head);
    let invite = fixture.store.get_invite(invite_id(2)).await.expect("get");
    assert_eq!(invite.parts().state, InviteState::Open);
    assert_eq!(invite.parts().attempts_left.get(), 5);
}

#[tokio::test]
async fn a_known_key_with_a_wrong_code_still_burns_an_attempt() {
    let fixture = Fixture::new().await;
    create(&fixture, 1).await;
    create(&fixture, 2).await;
    fixture
        .store
        .redeem_invite(redeem(1, hash(1), 10))
        .await
        .expect("redeem");
    let outcome = fixture
        .store
        .redeem_invite(redeem(2, hash(200), 10))
        .await
        .expect("redeem");
    assert_eq!(rejected(outcome), InviteRejection::WrongCode);
    let invite = fixture.store.get_invite(invite_id(2)).await.expect("get");
    assert_eq!(invite.parts().attempts_left.get(), 4);
}

async fn race(stores: Vec<SqliteMasterStore>) -> (usize, Vec<InviteRejection>) {
    let mut tasks = JoinSet::new();
    for (index, store) in stores.into_iter().enumerate() {
        let device = u8::try_from(index).expect("index") + 100;
        tasks.spawn(async move { store.redeem_invite(redeem(1, hash(1), device)).await });
    }
    let mut paired = 0;
    let mut rejections = Vec::new();
    let joined = timeout(JOIN_DEADLINE, async {
        while let Some(result) = tasks.join_next().await {
            match result.expect("join").expect("redeem") {
                RedeemOutcome::Paired(_) => paired += 1,
                RedeemOutcome::Rejected(rejection) => rejections.push(rejection),
            }
        }
    })
    .await;
    assert!(joined.is_ok(), "redeems missed their deadline");
    (paired, rejections)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_redeems_on_one_store_have_one_winner() {
    let fixture = Fixture::new().await;
    create(&fixture, 1).await;
    let stores = vec![fixture.store.clone(); 8];
    let (paired, rejections) = race(stores).await;
    assert_eq!(paired, 1);
    assert_eq!(rejections, [InviteRejection::Used; 7]);
    assert_eq!(
        fixture
            .store
            .list_devices(limit(16))
            .await
            .expect("list")
            .len(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_redeems_across_store_handles_have_one_winner() {
    let fixture = Fixture::new().await;
    create(&fixture, 1).await;
    let mut stores = Vec::new();
    for _ in 0..4 {
        stores.push(
            SqliteMasterStore::open(&fixture.path, OpenMode::Existing)
                .await
                .expect("open"),
        );
    }
    let (paired, rejections) = race(stores.clone()).await;
    assert_eq!(paired, 1);
    assert_eq!(rejections, [InviteRejection::Used; 3]);
    assert_eq!(
        fixture
            .store
            .list_devices(limit(16))
            .await
            .expect("list")
            .len(),
        1
    );
    for store in stores {
        store.close().await;
    }
}

#[tokio::test]
async fn capacity_counts_only_open_unexpired_invites() {
    let fixture = Fixture::new().await;
    let open = u8::try_from(INVITE_MAX_OPEN).expect("limit");
    for n in 1..=open {
        create(&fixture, n).await;
    }
    assert_eq!(
        kind_of(
            fixture
                .store
                .create_invite(new_invite(100, NOW), None)
                .await
        ),
        ErrorKind::LimitExceeded {
            limit: CatalogLimit::Invites
        }
    );
    fixture
        .store
        .create_invite(new_invite(100, NOW + TTL_MILLIS), None)
        .await
        .expect("the others have expired by then");
}

#[tokio::test]
async fn a_taken_invite_id_conflicts() {
    let fixture = Fixture::new().await;
    create(&fixture, 1).await;
    assert_eq!(
        kind_of(fixture.store.create_invite(new_invite(1, NOW), None).await),
        ErrorKind::Conflict {
            entity: CatalogEntity::Invite,
            field: "invite_id"
        }
    );
}

#[tokio::test]
async fn cancel_applies_to_open_invites_and_leaves_dead_ones() {
    let fixture = Fixture::new().await;
    create(&fixture, 1).await;
    create(&fixture, 2).await;
    let cancel = |n, offset| CancelInvite {
        invite_id: invite_id(n),
        at: at(offset),
    };
    let cancelled = fixture
        .store
        .cancel_invite(cancel(1, 5), fixture.write())
        .await
        .expect("cancel");
    assert_eq!(cancelled.parts().state, InviteState::Cancelled);
    let refused = fixture
        .store
        .redeem_invite(redeem(1, hash(1), 10))
        .await
        .expect("redeem");
    assert_eq!(rejected(refused), InviteRejection::Cancelled);

    let expired = fixture
        .store
        .cancel_invite(cancel(2, TTL_MILLIS), fixture.write())
        .await
        .expect("cancel");
    assert_eq!(expired.parts().state, InviteState::Open);

    assert_eq!(
        kind_of(
            fixture
                .store
                .cancel_invite(cancel(9, 5), fixture.write())
                .await
        ),
        ErrorKind::NotFound {
            entity: CatalogEntity::Invite
        }
    );
}

#[tokio::test]
async fn prune_deletes_dead_unused_invites_and_keeps_used_ones() {
    let fixture = Fixture::new().await;
    create(&fixture, 1).await;
    create(&fixture, 2).await;
    fixture
        .store
        .redeem_invite(redeem(1, hash(1), 10))
        .await
        .expect("redeem");
    assert_eq!(
        fixture
            .store
            .prune_invites(at(TTL_MILLIS))
            .await
            .expect("prune"),
        0,
        "the bound is exclusive"
    );
    assert_eq!(
        fixture
            .store
            .prune_invites(at(TTL_MILLIS + 1))
            .await
            .expect("prune"),
        1
    );
    let left = fixture.store.list_invites(limit(8)).await.expect("list");
    assert_eq!(left.len(), 1);
    assert_eq!(
        left.first().expect("invite").parts().invite_id,
        invite_id(1)
    );
}

#[tokio::test]
async fn invites_list_newest_first() {
    let fixture = Fixture::new().await;
    fixture
        .store
        .create_invite(new_invite(1, NOW), None)
        .await
        .expect("create");
    fixture
        .store
        .create_invite(new_invite(2, NOW + 1), None)
        .await
        .expect("create");
    let listed = fixture.store.list_invites(limit(8)).await.expect("list");
    let ids: Vec<_> = listed
        .iter()
        .map(|invite| invite.parts().invite_id)
        .collect();
    assert_eq!(ids, [invite_id(2), invite_id(1)]);
}

#[tokio::test]
async fn an_open_invite_without_attempts_is_corrupt() {
    let fixture = Fixture::new().await;
    create(&fixture, 1).await;
    let raw = fixture.raw().await;
    sqlx::query!("UPDATE invites SET attempts_left = 0")
        .execute(raw.pool())
        .await
        .expect("tamper");
    assert!(matches!(
        kind_of(fixture.store.get_invite(invite_id(1)).await),
        ErrorKind::Corrupt {
            entity: CatalogEntity::Invite,
            ..
        }
    ));
}

#[tokio::test]
async fn invite_debug_redacts_the_salt_and_hash() {
    let fixture = Fixture::new().await;
    let invite = fixture
        .store
        .create_invite(new_invite(171, NOW), None)
        .await
        .expect("create");
    let text = format!("{invite:?}");
    assert!(text.contains("<redacted>"));
    assert!(!text.contains("171, 171"));
}

#[tokio::test]
async fn no_file_of_the_database_contains_the_plaintext_code() {
    let code = b"plaintext-code-1";
    let fixture = Fixture::empty().await;
    fixture
        .store
        .initialize_master(new_master())
        .await
        .expect("init");
    // The service persists only the salted hash, and an outcome without the code.
    let mut write = fixture.write();
    write.outcome = outcome(b"invite id only");
    fixture
        .store
        .create_invite(new_invite(1, NOW), Some(write))
        .await
        .expect("create");
    fixture
        .store
        .redeem_invite(redeem(1, hash(1), 10))
        .await
        .expect("redeem");
    let directory = fixture.path.parent().expect("parent");
    let mut scanned = 0;
    for entry in std::fs::read_dir(directory).expect("read dir") {
        let bytes = std::fs::read(entry.expect("entry").path()).expect("read file");
        scanned += 1;
        assert!(!bytes.windows(code.len()).any(|window| window == code));
    }
    assert!(scanned > 0);
}
