use std::thread;

use client_state::{
    CacheWrite, CachedCursor, CatalogKey, CatalogRow, ClientCache, CursorScope, ErrorKind,
};
use id_base::{MasterId, ProjectId};

use crate::support::{Fixture, is_conflict, kind_of, session};

fn cursor(scope: CursorScope, master: MasterId, cursor: u64) -> CacheWrite {
    CacheWrite::Cursor {
        master,
        scope,
        cursor,
    }
}

#[test]
fn a_cursor_never_moves_backwards_with_two_writers() {
    let mut fixture = Fixture::new();
    let master = fixture.master(1);
    let mut gui = fixture.second();
    fixture
        .cache
        .apply(cursor(CursorScope::Sessions, master, 10))
        .expect("cli writes 10");
    gui.apply(cursor(CursorScope::Sessions, master, 5))
        .expect("gui writes a stale 5");
    assert_eq!(
        fixture.cache.load(master).expect("load").feed_cursor,
        Some(10)
    );

    let writers: Vec<_> = [(fixture.cache.clone(), 0_u64), (gui, 1)]
        .into_iter()
        .map(|(mut cache, parity)| {
            thread::spawn(move || {
                // One writer climbs, the other descends; both interleave.
                for step in 0..100_u64 {
                    let value = if parity == 0 {
                        step * 2
                    } else {
                        400 - step * 2
                    };
                    cache
                        .apply(cursor(CursorScope::Sessions, master, value))
                        .expect("write cursor");
                }
            })
        })
        .collect();
    for writer in writers {
        writer.join().expect("writer finished");
    }
    let loaded = fixture.cache.load(master).expect("load");
    assert_eq!(loaded.feed_cursor, Some(400));
    fixture
        .cache
        .apply(CacheWrite::FeedCursor { master, seq: 3 })
        .expect("stale feed cursor");
    assert_eq!(
        fixture.cache.load(master).expect("load").feed_cursor,
        Some(400)
    );
}

#[test]
fn queue_cursors_are_kept_per_session() {
    let mut fixture = Fixture::new();
    let master = fixture.master(1);
    for (scope, value) in [
        (CursorScope::Queue(session(1)), 7),
        (CursorScope::Queue(session(2)), 9),
        (CursorScope::Projects, 4),
    ] {
        fixture
            .cache
            .apply(cursor(scope, master, value))
            .expect("write");
    }
    let mut cursors = fixture.cache.load(master).expect("load").cursors;
    cursors.sort_by_key(|cursor| cursor.scope);
    assert_eq!(
        cursors,
        vec![
            CachedCursor {
                scope: CursorScope::Projects,
                cursor: 4
            },
            CachedCursor {
                scope: CursorScope::Queue(session(1)),
                cursor: 7
            },
            CachedCursor {
                scope: CursorScope::Queue(session(2)),
                cursor: 9
            },
        ]
    );
}

#[test]
fn a_cursor_above_the_sqlite_range_is_invalid() {
    let mut fixture = Fixture::new();
    let master = fixture.master(1);
    assert_eq!(
        kind_of(
            fixture
                .cache
                .apply(cursor(CursorScope::Sessions, master, u64::MAX))
        ),
        ErrorKind::Invalid { field: "cursor" }
    );
}

#[test]
fn catalog_rows_keep_the_highest_change_seq() {
    let mut fixture = Fixture::new();
    let master = fixture.master(1);
    let key = CatalogKey::Project(ProjectId::from_bytes([5; 16]));
    let row = |change_seq, byte| CatalogRow {
        key,
        change_seq,
        row: vec![byte; 4],
    };
    for (change_seq, byte) in [(2, 2), (1, 1), (2, 9)] {
        fixture
            .cache
            .apply(CacheWrite::Catalog {
                master,
                row: row(change_seq, byte),
            })
            .expect("write row");
    }
    assert_eq!(
        fixture.cache.load(master).expect("load").catalog,
        vec![row(2, 2)]
    );
    fixture
        .cache
        .apply(CacheWrite::Catalog {
            master,
            row: row(3, 3),
        })
        .expect("newer row");
    assert_eq!(
        fixture.cache.load(master).expect("load").catalog,
        vec![row(3, 3)]
    );
    fixture
        .cache
        .apply(CacheWrite::CatalogRemoved { master, key })
        .expect("remove");
    assert!(fixture.cache.load(master).expect("load").catalog.is_empty());
    let oversized = CatalogRow {
        key,
        change_seq: 4,
        row: vec![0; client_state::MAX_CATALOG_ROW_BYTES + 1],
    };
    assert_eq!(
        kind_of(fixture.cache.apply(CacheWrite::Catalog {
            master,
            row: oversized
        })),
        ErrorKind::Invalid { field: "row" }
    );
}

#[test]
fn cache_writes_for_an_unregistered_master_are_conflicts() {
    let mut fixture = Fixture::new();
    let unknown = MasterId::from_bytes([8; 32]);
    assert!(is_conflict(fixture.cache.apply(cursor(
        CursorScope::Sessions,
        unknown,
        1
    ))));
    assert!(is_conflict(fixture.cache.apply(CacheWrite::Records {
        master: unknown,
        session: session(1),
        records: crate::support::chain(session(1), 1, 0),
    })));
}
