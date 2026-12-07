use std::time::Duration;

use client_state::{CacheWrite, ClientCache, ErrorKind};
use event_records::EventHash;
use hn_code_client_cache_sqlite::CacheLimits;
use id_base::{MasterId, SessionId};

use crate::support::{Fixture, chain, is_conflict, kind_of, session};

fn store(
    cache: &mut hn_code_client_cache_sqlite::SqliteClientCache,
    master: MasterId,
    id: SessionId,
    records: Vec<client_state::CachedRecord>,
) -> Result<(), client_state::Error> {
    cache.apply(CacheWrite::Records {
        master,
        session: id,
        records,
    })
}

#[test]
fn verified_records_round_trip_in_chain_order() {
    let mut fixture = Fixture::new();
    let master = fixture.master(1);
    let records = chain(session(1), 4, 0);
    let (head, tail) = records.split_at(2);
    store(&mut fixture.cache, master, session(1), head.to_vec()).expect("head");
    store(&mut fixture.cache, master, session(1), tail.to_vec()).expect("tail");
    let loaded = fixture.cache.load(master).expect("load");
    assert_eq!(loaded.sessions, vec![(session(1), records.clone())]);
    assert!(loaded.dropped.is_empty());
    assert_eq!(
        fixture
            .cache
            .load_session(master, session(1))
            .expect("load one"),
        Some(records)
    );
}

#[test]
fn a_tampered_record_drops_the_session_and_signals_a_refetch() {
    let mut fixture = Fixture::new();
    let master = fixture.master(1);
    store(
        &mut fixture.cache,
        master,
        session(1),
        chain(session(1), 3, 0),
    )
    .expect("store");
    store(
        &mut fixture.cache,
        master,
        session(2),
        chain(session(2), 2, 0),
    )
    .expect("store");
    fixture.raw(|db| async move {
        let session_id = session(1).into_bytes().to_vec();
        let mut record = sqlx::query_scalar!(
            "SELECT record FROM events WHERE session_id = ?1 AND seq = 2",
            session_id
        )
        .fetch_one(db.pool())
        .await
        .expect("read record");
        if let Some(byte) = record.last_mut() {
            *byte ^= 0x01;
        }
        sqlx::query!(
            "UPDATE events SET record = ?1 WHERE session_id = ?2 AND seq = 2",
            record,
            session_id
        )
        .execute(db.pool())
        .await
        .expect("tamper");
    });
    let loaded = fixture.cache.load(master).expect("load");
    assert_eq!(loaded.dropped, vec![session(1)]);
    assert_eq!(
        loaded
            .sessions
            .iter()
            .map(|(id, _)| *id)
            .collect::<Vec<_>>(),
        vec![session(2)]
    );
    let again = fixture.cache.load(master).expect("reload");
    assert!(again.dropped.is_empty(), "the session was removed");
    store(
        &mut fixture.cache,
        master,
        session(1),
        chain(session(1), 3, 0),
    )
    .expect("refetched");
    assert_eq!(fixture.cache.load(master).expect("load").sessions.len(), 2);
}

#[test]
fn a_tampered_hash_column_or_missing_record_drops_the_session() {
    let mut fixture = Fixture::new();
    let master = fixture.master(1);
    store(
        &mut fixture.cache,
        master,
        session(1),
        chain(session(1), 3, 0),
    )
    .expect("store");
    store(
        &mut fixture.cache,
        master,
        session(2),
        chain(session(2), 3, 0),
    )
    .expect("store");
    fixture.raw(|db| async move {
        let first = session(1).into_bytes().to_vec();
        let second = session(2).into_bytes().to_vec();
        let zero = vec![0_u8; 32];
        sqlx::query!(
            "UPDATE events SET hash = ?1 WHERE session_id = ?2 AND seq = 3",
            zero,
            first
        )
        .execute(db.pool())
        .await
        .expect("tamper hash");
        sqlx::query!(
            "DELETE FROM events WHERE session_id = ?1 AND seq = 2",
            second
        )
        .execute(db.pool())
        .await
        .expect("delete record");
    });
    let loaded = fixture.cache.load(master).expect("load");
    assert_eq!(loaded.dropped, vec![session(1), session(2)]);
    assert!(loaded.sessions.is_empty());
}

#[test]
fn two_writers_storing_the_same_chain_is_idempotent() {
    let mut fixture = Fixture::new();
    let mut other = fixture.second();
    let master = fixture.master(1);
    let records = chain(session(1), 3, 0);
    store(&mut fixture.cache, master, session(1), records.clone()).expect("first writer");
    store(&mut other, master, session(1), records.clone()).expect("second writer");
    store(&mut other, master, session(1), records.clone()).expect("repeat");
    assert_eq!(
        fixture.cache.load(master).expect("load").sessions,
        vec![(session(1), records)]
    );
}

#[test]
fn a_record_that_differs_from_the_cached_chain_is_a_conflict() {
    let mut fixture = Fixture::new();
    let master = fixture.master(1);
    store(
        &mut fixture.cache,
        master,
        session(1),
        chain(session(1), 2, 0),
    )
    .expect("store");
    assert!(is_conflict(store(
        &mut fixture.cache,
        master,
        session(1),
        chain(session(1), 3, 50)
    )));
}

#[test]
fn records_that_skip_ahead_or_lack_a_genesis_are_conflicts() {
    let mut fixture = Fixture::new();
    let master = fixture.master(1);
    let records = chain(session(1), 5, 0);
    let (head, rest) = records.split_at(2);
    assert!(is_conflict(store(
        &mut fixture.cache,
        master,
        session(1),
        rest.to_vec()
    )));
    store(&mut fixture.cache, master, session(1), head.to_vec()).expect("head");
    let gap = rest.get(1..).expect("records after seq 3").to_vec();
    assert!(is_conflict(store(
        &mut fixture.cache,
        master,
        session(1),
        gap
    )));
    assert_eq!(
        fixture
            .cache
            .load_session(master, session(1))
            .expect("load")
            .map(|records| records.len()),
        Some(2)
    );
}

#[test]
fn a_record_whose_claimed_hash_or_session_is_wrong_is_rejected() {
    let mut fixture = Fixture::new();
    let master = fixture.master(1);
    let mut records = chain(session(1), 1, 0);
    if let Some(record) = records.first_mut() {
        record.hash = EventHash::from_bytes([0; 32]);
    }
    assert_eq!(
        kind_of(store(&mut fixture.cache, master, session(1), records)),
        ErrorKind::Invalid { field: "hash" }
    );
    assert!(is_conflict(store(
        &mut fixture.cache,
        master,
        session(2),
        chain(session(1), 1, 0)
    )));
}

#[test]
fn least_recently_used_sessions_are_evicted_over_the_session_limit() {
    let mut fixture = Fixture::with_limits(CacheLimits::new(2, u64::MAX));
    let master = fixture.master(1);
    for n in 1..=2 {
        store(
            &mut fixture.cache,
            master,
            session(n),
            chain(session(n), 2, 0),
        )
        .expect("store");
        std::thread::sleep(Duration::from_millis(5));
    }
    fixture
        .cache
        .load_session(master, session(1))
        .expect("touch session 1");
    std::thread::sleep(Duration::from_millis(5));
    store(
        &mut fixture.cache,
        master,
        session(3),
        chain(session(3), 2, 0),
    )
    .expect("store");
    let ids: Vec<SessionId> = fixture
        .cache
        .load(master)
        .expect("load")
        .sessions
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(ids, vec![session(1), session(3)]);
}

#[test]
fn the_byte_limit_evicts_other_sessions_but_keeps_the_one_written() {
    let mut fixture = Fixture::with_limits(CacheLimits::new(10, 1));
    let master = fixture.master(1);
    store(
        &mut fixture.cache,
        master,
        session(1),
        chain(session(1), 2, 0),
    )
    .expect("store");
    store(
        &mut fixture.cache,
        master,
        session(2),
        chain(session(2), 2, 0),
    )
    .expect("store");
    let ids: Vec<SessionId> = fixture
        .cache
        .load(master)
        .expect("load")
        .sessions
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(ids, vec![session(2)]);
}
