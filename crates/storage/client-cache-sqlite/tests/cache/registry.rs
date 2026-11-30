use client_state::{ClientRegistry, ErrorKind, MasterState};
use id_base::MasterId;

use crate::support::{Fixture, at, is_conflict, kind_of, registry_record};

#[test]
fn registry_round_trips_with_the_device_key_alias() {
    let fixture = Fixture::new();
    let first = registry_record(1);
    let second = registry_record(2);
    fixture.cache.upsert_master(&second).expect("second");
    fixture.cache.upsert_master(&first).expect("first");
    let masters = fixture.cache.masters().expect("masters");
    assert_eq!(masters, vec![first.clone(), second]);
    assert_eq!(
        masters
            .first()
            .map(|record| record.credential_alias.as_str()),
        Some("master-01")
    );
    assert_eq!(first.master_id(), MasterId::from_static_pub(&[1; 32]));
}

#[test]
fn upsert_replaces_the_entry_and_record_ready_stamps_it() {
    let fixture = Fixture::new();
    let mut record = registry_record(1);
    fixture.cache.upsert_master(&record).expect("insert");
    record.label = String::from("renamed");
    record.endpoints = vec![String::from("ws://127.0.0.1:1")];
    record.auto_connect = false;
    fixture.cache.upsert_master(&record).expect("replace");
    fixture
        .cache
        .record_ready(record.master_id(), at(500))
        .expect("ready");
    record.last_ready_at = Some(at(500));
    assert_eq!(fixture.cache.masters().expect("masters"), vec![record]);
}

type Mutation = fn(&mut client_state::RegistryRecord);

#[test]
fn out_of_bounds_values_are_invalid_and_change_nothing() {
    let fixture = Fixture::new();
    let cases: [(&str, Mutation); 6] = [
        ("label", |record| record.label = String::new()),
        ("label", |record| record.label = "x".repeat(65)),
        ("endpoints", |record| record.endpoints = Vec::new()),
        ("endpoints", |record| {
            record.endpoints = vec![String::from("ws://a"); 9];
        }),
        ("endpoints", |record| {
            record.endpoints = vec![String::from("ws://a\nws://b")];
        }),
        ("credential_alias", |record| {
            record.credential_alias = String::new()
        }),
    ];
    for (field, mutate) in cases {
        let mut record = registry_record(1);
        mutate(&mut record);
        assert_eq!(
            kind_of(fixture.cache.upsert_master(&record)),
            ErrorKind::Invalid { field }
        );
    }
    assert!(fixture.cache.masters().expect("masters").is_empty());
}

#[test]
fn a_credential_alias_of_another_master_is_a_conflict() {
    let fixture = Fixture::new();
    fixture.master(1);
    let mut other = registry_record(2);
    other.credential_alias = registry_record(1).credential_alias;
    assert!(is_conflict(fixture.cache.upsert_master(&other)));
    assert_eq!(fixture.cache.masters().expect("masters").len(), 1);
}

#[test]
fn unknown_masters_cannot_be_marked_ready_or_revoked() {
    let fixture = Fixture::new();
    let unknown = MasterId::from_bytes([4; 32]);
    assert!(is_conflict(fixture.cache.record_ready(unknown, at(0))));
    assert!(is_conflict(fixture.cache.revoke_master(unknown)));
    fixture
        .cache
        .remove_master(unknown)
        .expect("absent remove is fine");
}

#[test]
fn a_row_whose_id_does_not_match_its_key_is_reported_not_returned() {
    let fixture = Fixture::new();
    let master = fixture.master(1);
    fixture.raw(|db| async move {
        let old = master.into_bytes().to_vec();
        let forged = vec![0xAB_u8; 32];
        sqlx::query!(
            "UPDATE masters SET master_id = ?1 WHERE master_id = ?2",
            forged,
            old
        )
        .execute(db.pool())
        .await
        .expect("forge id");
    });
    assert!(matches!(
        kind_of(fixture.cache.masters()),
        ErrorKind::Port { .. }
    ));
}

#[test]
fn revoked_state_round_trips() {
    let fixture = Fixture::new();
    let master = fixture.master(1);
    fixture.cache.revoke_master(master).expect("revoke");
    let masters = fixture.cache.masters().expect("masters");
    assert_eq!(
        masters.first().map(|record| record.state),
        Some(MasterState::Revoked)
    );
}

#[test]
fn re_registering_a_master_replaces_its_address_and_keeps_its_cache() {
    use client_state::{CacheWrite, ClientCache, CursorScope};
    let mut fixture = Fixture::new();
    let master = fixture.master(1);
    fixture
        .cache
        .apply(CacheWrite::Cursor {
            master,
            scope: CursorScope::Sessions,
            cursor: 7,
        })
        .expect("cursor");
    let mut record = registry_record(1);
    record.endpoints = vec![String::from("ws://127.0.0.1:9999")];
    fixture.cache.upsert_master(&record).expect("re-register");
    let masters = fixture.cache.masters().expect("masters");
    assert_eq!(masters.len(), 1);
    assert_eq!(
        masters.first().map(|record| record.endpoints.clone()),
        Some(vec![String::from("ws://127.0.0.1:9999")])
    );
    assert_eq!(
        fixture.cache.load(master).expect("load").feed_cursor,
        Some(7)
    );

    // An invalid replacement is refused and the stored address stays.
    record.endpoints = Vec::new();
    assert_eq!(
        kind_of(fixture.cache.upsert_master(&record)),
        ErrorKind::Invalid { field: "endpoints" }
    );
    assert_eq!(
        fixture
            .cache
            .masters()
            .expect("masters")
            .first()
            .map(|record| record.endpoints.clone()),
        Some(vec![String::from("ws://127.0.0.1:9999")])
    );
}
