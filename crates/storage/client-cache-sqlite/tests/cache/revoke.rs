use client_state::{
    CacheWrite, CachedMaster, CatalogKey, CatalogRow, ClientCache, ClientRegistry, CursorScope,
    MasterState, OutboxStore,
};
use id_base::{MasterId, ProjectId};

use crate::support::{Fixture, at, chain, intent, is_conflict, owner, session};

fn populate(fixture: &mut Fixture, master: MasterId) {
    let writes = [
        CacheWrite::Records {
            master,
            session: session(1),
            records: chain(session(1), 2, 0),
        },
        CacheWrite::Cursor {
            master,
            scope: CursorScope::Sessions,
            cursor: 4,
        },
        CacheWrite::Catalog {
            master,
            row: CatalogRow {
                key: CatalogKey::Project(ProjectId::from_bytes([1; 16])),
                change_seq: 1,
                row: vec![1],
            },
        },
    ];
    for write in writes {
        fixture.cache.apply(write).expect("cache write");
    }
    fixture
        .cache
        .put_intent(owner(1), &intent(master, 1), at(0))
        .expect("outbox");
}

#[test]
fn revoking_a_master_purges_its_cache_and_outbox_but_keeps_the_entry() {
    let mut fixture = Fixture::new();
    let revoked = fixture.master(1);
    let other = fixture.master(2);
    populate(&mut fixture, revoked);
    populate(&mut fixture, other);
    let before = fixture.cache.load(other).expect("load other");

    fixture.cache.revoke_master(revoked).expect("revoke");

    assert_eq!(
        fixture.cache.load(revoked).expect("load"),
        CachedMaster::default()
    );
    assert!(
        fixture
            .cache
            .claim_intents(owner(1), revoked, at(0))
            .expect("claim")
            .is_empty()
    );
    let states: Vec<_> = fixture
        .cache
        .masters()
        .expect("masters")
        .into_iter()
        .map(|record| (record.master_id(), record.state))
        .collect();
    assert_eq!(
        states,
        vec![
            (revoked, MasterState::Revoked),
            (other, MasterState::Active)
        ]
    );
    assert_eq!(fixture.cache.load(other).expect("load other"), before);
    assert_eq!(
        fixture
            .cache
            .claim_intents(owner(1), other, at(0))
            .expect("claim other")
            .len(),
        1
    );
}

#[test]
fn writes_for_a_revoked_master_are_refused() {
    let mut fixture = Fixture::new();
    let master = fixture.master(1);
    fixture.cache.revoke_master(master).expect("revoke");
    assert!(is_conflict(fixture.cache.apply(CacheWrite::Records {
        master,
        session: session(1),
        records: chain(session(1), 1, 0),
    })));
    assert!(is_conflict(fixture.cache.apply(CacheWrite::Cursor {
        master,
        scope: CursorScope::Sessions,
        cursor: 1,
    })));
    assert!(is_conflict(fixture.cache.put_intent(
        owner(1),
        &intent(master, 1),
        at(0)
    )));
}

#[test]
fn purge_master_empties_the_cache_but_keeps_registry_and_outbox() {
    let mut fixture = Fixture::new();
    let master = fixture.master(1);
    populate(&mut fixture, master);
    fixture
        .cache
        .apply(CacheWrite::PurgeMaster { master })
        .expect("purge");
    assert_eq!(
        fixture.cache.load(master).expect("load"),
        CachedMaster::default()
    );
    assert_eq!(fixture.cache.masters().expect("masters").len(), 1);
    assert_eq!(
        fixture
            .cache
            .claim_intents(owner(1), master, at(0))
            .expect("claim")
            .len(),
        1
    );
}

#[test]
fn removing_a_master_deletes_everything_stored_for_it() {
    let mut fixture = Fixture::new();
    let master = fixture.master(1);
    populate(&mut fixture, master);
    fixture.cache.remove_master(master).expect("remove");
    assert!(fixture.cache.masters().expect("masters").is_empty());
    assert_eq!(
        fixture.cache.load(master).expect("load"),
        CachedMaster::default()
    );
    let leftovers = fixture.raw(|db| async move {
        sqlx::query_scalar!(
            r#"SELECT (SELECT COUNT(*) FROM events) + (SELECT COUNT(*) FROM outbox)
                + (SELECT COUNT(*) FROM cursors) AS "count!: i64""#
        )
        .fetch_one(db.pool())
        .await
        .expect("count")
    });
    assert_eq!(leftovers, 0);
}
