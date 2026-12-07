use client_state::{
    CacheWrite, CachedMaster, ClientCache, ClientRegistry, CursorScope, OutboxStore,
};
use hn_code_client_cache_sqlite::{OpenOutcome, RebuiltRegistry, SqliteClientCache};

use crate::support::{Fixture, at, chain, intent, owner, registry_record, session};

pub fn populated() -> Fixture {
    let mut fixture = Fixture::new();
    let master = fixture.master(1);
    fixture.master(2);
    fixture
        .cache
        .apply(CacheWrite::Records {
            master,
            session: session(1),
            records: chain(session(1), 2, 0),
        })
        .expect("records");
    fixture
        .cache
        .apply(CacheWrite::Cursor {
            master,
            scope: CursorScope::Sessions,
            cursor: 3,
        })
        .expect("cursor");
    for n in 1..=2 {
        fixture
            .cache
            .put_intent(owner(1), &intent(master, n), at(0))
            .expect("outbox");
    }
    fixture
}

pub fn assert_rebuilt(fixture: &Fixture) {
    let mut reopened = SqliteClientCache::open(&fixture.path).expect("reopen");
    assert_eq!(
        reopened.outcome(),
        OpenOutcome::Rebuilt {
            registry: RebuiltRegistry::Kept
        }
    );
    assert_eq!(
        reopened.masters().expect("masters"),
        vec![registry_record(1), registry_record(2)]
    );
    let master = registry_record(1).master_id();
    assert_eq!(
        reopened.load(master).expect("load"),
        CachedMaster::default()
    );
    assert_eq!(
        reopened
            .claim_intents(owner(1), master, at(0))
            .expect("claim"),
        Vec::new(),
        "the outbox is not carried across a schema change"
    );
    let again = SqliteClientCache::open(&fixture.path).expect("open after rebuild");
    assert_eq!(again.outcome(), OpenOutcome::Opened);
    let parent = fixture.path.parent().expect("parent");
    let mut names: Vec<String> = std::fs::read_dir(parent)
        .expect("list dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.contains("rebuild"))
        .collect();
    names.sort();
    assert!(names.is_empty(), "no rebuild leftovers: {names:?}");
}

/// Records a migration this build does not know.
pub fn add_unknown_migration(fixture: &Fixture) {
    fixture.raw(|db| async move {
        sqlx::query!(
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
             VALUES (9999, 'from the future', 1, x'00', 0)"
        )
        .execute(db.pool())
        .await
        .expect("insert migration");
    });
}

#[test]
fn an_unknown_applied_migration_keeps_masters_and_drops_outbox_and_cache() {
    let fixture = populated();
    add_unknown_migration(&fixture);
    fixture.cache.close().expect("close");
    assert_rebuilt(&fixture);
}

#[test]
fn a_changed_migration_checksum_keeps_masters_and_drops_outbox_and_cache() {
    let fixture = populated();
    fixture.raw(|db| async move {
        sqlx::query!("UPDATE _sqlx_migrations SET checksum = x'00'")
            .execute(db.pool())
            .await
            .expect("change checksum");
    });
    fixture.cache.close().expect("close");
    assert_rebuilt(&fixture);
}
