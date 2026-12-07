//! Rebuilds of damaged files, and rebuilds racing other handles (D-54).
use std::sync::Barrier;

use client_state::{CachedMaster, ClientCache, ClientRegistry, OutboxStore};
use hn_code_client_cache_sqlite::{ErrorKind, OpenOutcome, RebuiltRegistry, SqliteClientCache};
use tempfile::TempDir;

use crate::schema::{add_unknown_migration, assert_rebuilt, populated};
use crate::support::{at, owner, registry_record};

fn assert_fresh(cache: &mut SqliteClientCache) {
    let dropped = OpenOutcome::Rebuilt {
        registry: RebuiltRegistry::Dropped,
    };
    assert_eq!(cache.outcome(), dropped);
    assert_eq!(cache.masters().expect("masters"), Vec::new());
    let master = registry_record(1).master_id();
    assert_eq!(cache.load(master).expect("load"), CachedMaster::default());
    assert_eq!(
        cache.claim_intents(owner(1), master, at(0)).expect("claim"),
        Vec::new()
    );
}

#[test]
fn a_file_that_is_not_a_database_is_replaced_by_a_fresh_one() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("client.db");
    std::fs::write(&path, vec![0xA5; 8192]).expect("write garbage");
    let mut cache = SqliteClientCache::open(&path).expect("open over garbage");
    assert_fresh(&mut cache);
    cache.close().expect("close");
    let again = SqliteClientCache::open(&path).expect("reopen");
    assert_eq!(again.outcome(), OpenOutcome::Opened);
}

#[test]
fn an_unreadable_registry_on_a_mismatch_yields_a_fresh_database() {
    let fixture = populated();
    fixture.raw(|db| async move {
        // A pinned key that no longer matches its id fails validation on read.
        sqlx::query!(
            "UPDATE masters SET master_static_pub = zeroblob(32) WHERE label = 'master 1'"
        )
        .execute(db.pool())
        .await
        .expect("tamper key");
    });
    add_unknown_migration(&fixture);
    fixture.cache.close().expect("close");
    let mut cache = SqliteClientCache::open(&fixture.path).expect("open");
    assert_fresh(&mut cache);
}

#[test]
fn a_rebuild_waits_for_an_open_handle_and_leaves_the_file_alone() {
    let fixture = populated();
    add_unknown_migration(&fixture);
    let before = fixture.cache.masters().expect("masters before");
    let error = SqliteClientCache::open(&fixture.path).expect_err("handle still open");
    assert_eq!(error.kind(), ErrorKind::Busy);
    assert_eq!(fixture.cache.masters().expect("masters after"), before);
    assert_eq!(
        fixture
            .cache
            .claim_intents(owner(1), registry_record(1).master_id(), at(0))
            .expect("claim")
            .len(),
        2,
        "the open handle's outbox is untouched"
    );
    fixture.cache.close().expect("close");
    assert_rebuilt(&fixture);
}

#[test]
fn concurrent_opens_of_a_mismatched_file_rebuild_it_once() {
    let fixture = populated();
    add_unknown_migration(&fixture);
    fixture.cache.close().expect("close");
    let handles = 4;
    let barrier = Barrier::new(handles);
    let caches: Vec<SqliteClientCache> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..handles)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    SqliteClientCache::open(&fixture.path).expect("concurrent open")
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().expect("open thread"))
            .collect()
    });
    let rebuilt = caches
        .iter()
        .filter(|cache| {
            cache.outcome()
                == OpenOutcome::Rebuilt {
                    registry: RebuiltRegistry::Kept,
                }
        })
        .count();
    assert_eq!(rebuilt, 1, "exactly one open rebuilds");
    for cache in &caches {
        assert_eq!(
            cache.masters().expect("masters"),
            vec![registry_record(1), registry_record(2)]
        );
    }
    // A write through one handle is seen by another: they share one file.
    let master = registry_record(1).master_id();
    let first = caches.first().expect("first");
    first
        .put_intent(owner(3), &crate::support::intent(master, 9), at(0))
        .expect("write");
    let last = caches.last().expect("last");
    assert_eq!(
        last.claim_intents(owner(3), master, at(0))
            .expect("claim")
            .len(),
        1
    );
}
