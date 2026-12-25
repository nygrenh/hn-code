//! Feed merging, hidden rows, the tombstone floor and snapshot decisions.
use catalog::{
    Actor, AttentionChange, AttentionState, CatalogChange, CatalogEntity, DeleteSessionBegin,
    DeleteSessionFinish, ErrorKind, FeedChange, FeedCursor, FeedPage, FeedRead, FeedResume,
    IndexUpdate, MasterStore, Resolutions, SessionStatus, TOMBSTONE_KEEP_AGE,
    TOMBSTONE_KEEP_NEWEST, TombstoneRetention,
};
use id_base::TurnId;
use time_base::Timestamp;

use crate::support::{Fixture, at, kind_of, limit, outcome, project_id, session_id, summary};

fn changes<T>(read: FeedRead<T>) -> FeedPage<T> {
    match read {
        FeedRead::Changes(page) => page,
        FeedRead::SnapshotRequired => panic!("unexpected snapshot"),
    }
}

fn cursor(seq: i64) -> FeedCursor {
    FeedCursor::try_from(seq).expect("cursor")
}

async fn delete(fixture: &Fixture, n: u8) {
    let claim = fixture.claim();
    fixture
        .store
        .delete_session_begin(DeleteSessionBegin {
            session_id: session_id(n),
            by: Actor::Master,
            at: at(30),
            claim: claim.clone(),
        })
        .await
        .expect("begin");
    fixture
        .store
        .delete_session_finish(DeleteSessionFinish {
            session_id: session_id(n),
            removed_by: Actor::Master,
            removed_at: at(40),
            outcome: outcome(b"finished"),
        })
        .await
        .expect("finish");
}

/// Inserts `count` old session tombstones, seqs included, directly.
async fn seed_tombstones(fixture: &Fixture, count: i64) -> i64 {
    let first = fixture.head().await + 1;
    let raw = fixture.raw().await;
    sqlx::query!(
        "WITH RECURSIVE numbers(n) AS (
           SELECT ?1 UNION ALL SELECT n + 1 FROM numbers WHERE n + 1 < ?1 + ?2
         )
         INSERT INTO catalog_tombstones (change_seq, scope, entity_id, removed_at, removed_by_kind)
         SELECT n, 'session', zeroblob(16), 1000, 'master' FROM numbers",
        first,
        count,
    )
    .execute(raw.pool())
    .await
    .expect("seed tombstones");
    sqlx::query!(
        "UPDATE master_metadata SET next_change_seq = next_change_seq + ?1",
        count
    )
    .execute(raw.pool())
    .await
    .expect("bump counter");
    raw.close().await;
    first
}

fn session_seq(change: &FeedChange) -> (i64, Option<u8>) {
    let id = match &change.change {
        CatalogChange::SessionUpsert(entry) => entry.parts().session_id.as_bytes().first().copied(),
        CatalogChange::SessionRemoved(id) => id.as_bytes().first().copied(),
        CatalogChange::ProjectUpsert(_) => None,
    };
    (change.seq.get(), id)
}

#[tokio::test]
async fn an_empty_master_has_empty_feeds_and_no_position() {
    let fixture = Fixture::empty().await;
    assert_eq!(
        kind_of(fixture.store.feed_position().await),
        ErrorKind::NotFound {
            entity: CatalogEntity::Master
        }
    );
    let page = changes(
        fixture
            .store
            .session_list_feed_since(FeedCursor::MIN, limit(8))
            .await
            .expect("feed"),
    );
    assert!(page.items.is_empty());
    assert_eq!(page.next, FeedCursor::MIN);
    assert!(!page.more);
    assert_eq!(
        fixture
            .store
            .session_list_feed_since(cursor(1), limit(8))
            .await
            .expect("feed"),
        FeedRead::SnapshotRequired
    );
}

#[tokio::test]
async fn the_feed_merges_projects_sessions_and_tombstones_by_seq() {
    let fixture = Fixture::new().await;
    let project = fixture.project(1).await;
    fixture.session(project.project_id, 5).await;
    fixture.session(project.project_id, 6).await;
    delete(&fixture, 6).await;
    let page = changes(
        fixture
            .store
            .session_list_feed_since(FeedCursor::MIN, limit(16))
            .await
            .expect("feed"),
    );
    let seqs: Vec<_> = page.items.iter().map(|change| change.seq).collect();
    let mut sorted = seqs.clone();
    sorted.sort();
    assert_eq!(seqs, sorted);
    assert!(matches!(
        page.items.first().expect("first").change,
        CatalogChange::ProjectUpsert(_)
    ));
    assert!(page.items.iter().any(|change| matches!(
        &change.change,
        CatalogChange::SessionUpsert(entry) if entry.parts().session_id == session_id(5)
    )));
    assert!(page.items.iter().any(|change| matches!(
        change.change,
        CatalogChange::SessionRemoved(id) if id == session_id(6)
    )));
    assert_eq!(page.items.len(), 3, "each entity appears once");
    assert!(!page.more);
}

#[tokio::test]
async fn creating_rows_are_hidden_but_the_cursor_passes_them() {
    let fixture = Fixture::new().await;
    let project = fixture.project(1).await;
    let (creating, _) = fixture.creating(project.project_id, 5).await;
    let page = changes(
        fixture
            .store
            .session_list_feed_since(project.change_seq.into(), limit(16))
            .await
            .expect("feed"),
    );
    assert!(page.items.is_empty());
    assert_eq!(page.next, creating.parts().change_seq.into());
}

#[tokio::test]
async fn a_deleting_row_reads_as_removed_and_its_attention_is_hidden() {
    let fixture = Fixture::new().await;
    let project = fixture.project(1).await;
    fixture.session(project.project_id, 5).await;
    let update = IndexUpdate::new(
        session_id(5),
        summary(5, 2, SessionStatus::Idle),
        AttentionChange::Set {
            state: AttentionState::TurnFinished {
                turn_id: TurnId::from_bytes([9; 16]),
            },
            at: at(1),
            detail: None,
        },
        Resolutions::default(),
    )
    .expect("update");
    fixture
        .store
        .apply_index_update(update)
        .await
        .expect("apply");
    let deleting = fixture
        .store
        .delete_session_begin(DeleteSessionBegin {
            session_id: session_id(5),
            by: Actor::Master,
            at: at(30),
            claim: fixture.claim(),
        })
        .await
        .expect("begin");
    let page = changes(
        fixture
            .store
            .session_list_feed_since(FeedCursor::MIN, limit(16))
            .await
            .expect("feed"),
    );
    assert!(page.items.iter().any(|change| {
        change.seq == deleting.parts().change_seq
            && matches!(change.change, CatalogChange::SessionRemoved(id) if id == session_id(5))
    }));

    let attention = changes(
        fixture
            .store
            .attention_feed_since(FeedCursor::MIN, limit(16))
            .await
            .expect("feed"),
    );
    assert!(attention.items.is_empty());
    assert!(
        attention.next > FeedCursor::MIN,
        "the row was still scanned"
    );
    assert!(
        fixture
            .store
            .list_attention(None, limit(8))
            .await
            .expect("list")
            .items
            .is_empty()
    );
}

#[tokio::test]
async fn paging_visits_every_change_once_across_sources() {
    let fixture = Fixture::new().await;
    let project = fixture.project(1).await;
    let second = fixture.project(2).await;
    assert_eq!(second.project_id, project_id(2));
    for n in [5, 6, 7] {
        fixture.session(project.project_id, n).await;
    }
    delete(&fixture, 6).await;

    let mut seen = Vec::new();
    let mut position = FeedCursor::MIN;
    loop {
        let page = changes(
            fixture
                .store
                .session_list_feed_since(position, limit(2))
                .await
                .expect("feed"),
        );
        assert!(page.next >= position);
        seen.extend(page.items.iter().map(session_seq));
        position = page.next;
        if !page.more {
            break;
        }
    }
    let ids: Vec<_> = seen.iter().map(|(_, id)| *id).collect();
    assert_eq!(ids, [None, None, Some(5), Some(7), Some(6)]);
    let seqs: Vec<_> = seen.iter().map(|(seq, _)| *seq).collect();
    assert!(seqs.is_sorted());
}

#[tokio::test]
async fn updated_rows_coalesce_to_their_current_state() {
    let fixture = Fixture::new().await;
    let project = fixture.project(1).await;
    fixture.session(project.project_id, 5).await;
    let start: FeedCursor = fixture
        .store
        .get_session(session_id(5))
        .await
        .expect("get")
        .parts()
        .change_seq
        .into();
    for version in [2, 3, 4] {
        let update = IndexUpdate::new(
            session_id(5),
            summary(5, version, SessionStatus::Idle),
            AttentionChange::Keep,
            Resolutions::default(),
        )
        .expect("update");
        fixture
            .store
            .apply_index_update(update)
            .await
            .expect("apply");
    }
    let page = changes(
        fixture
            .store
            .session_list_feed_since(start, limit(16))
            .await
            .expect("feed"),
    );
    assert_eq!(page.items.len(), 1);
    let CatalogChange::SessionUpsert(entry) = &page.items.first().expect("change").change else {
        panic!("expected an upsert");
    };
    assert_eq!(entry.parts().summary.summary_version.get(), 4);
}

#[tokio::test]
async fn a_cursor_beyond_the_head_needs_a_snapshot() {
    let fixture = Fixture::new().await;
    fixture.project(1).await;
    let beyond = cursor(fixture.head().await + 1);
    assert_eq!(
        fixture
            .store
            .session_list_feed_since(beyond, limit(8))
            .await
            .expect("feed"),
        FeedRead::SnapshotRequired
    );
    assert_eq!(
        fixture
            .store
            .attention_feed_since(beyond, limit(8))
            .await
            .expect("feed"),
        FeedRead::SnapshotRequired
    );
}

#[tokio::test]
async fn prune_keeps_the_newest_tombstones_and_a_cursor_below_the_floor_gets_a_snapshot() {
    let fixture = Fixture::new().await;
    let extra = 5;
    let keep = i64::try_from(TOMBSTONE_KEEP_NEWEST).expect("keep");
    let first = seed_tombstones(&fixture, keep + extra).await;
    let highest_pruned = first + extra - 1;
    let retention = TombstoneRetention::at(at(0));

    let floor = fixture
        .store
        .prune_tombstones(retention)
        .await
        .expect("prune");
    assert_eq!(floor.get(), highest_pruned);
    let position = fixture.store.feed_position().await.expect("position");
    assert_eq!(position.floor(), floor);
    assert_eq!(fixture.master().await.parts().tombstone_floor, floor);

    let below = cursor(highest_pruned - 1);
    assert_eq!(position.resume(below), FeedResume::SnapshotRequired);
    assert_eq!(
        fixture
            .store
            .session_list_feed_since(below, limit(8))
            .await
            .expect("feed"),
        FeedRead::SnapshotRequired,
        "removals below the floor are lost"
    );
    assert_eq!(
        fixture
            .store
            .attention_feed_since(below, limit(8))
            .await
            .expect("feed"),
        FeedRead::SnapshotRequired
    );

    let page = changes(
        fixture
            .store
            .session_list_feed_since(cursor(highest_pruned), limit(8))
            .await
            .expect("a cursor at the floor is complete"),
    );
    assert_eq!(page.items.first().expect("change").seq.get(), first + extra);
    assert!(page.more);

    let again = fixture
        .store
        .prune_tombstones(retention)
        .await
        .expect("prune");
    assert_eq!(again, floor, "nothing more is prunable");
}

#[tokio::test]
async fn young_tombstones_survive_prune_even_outside_the_newest_rank() {
    let fixture = Fixture::new().await;
    let keep = i64::try_from(TOMBSTONE_KEEP_NEWEST).expect("keep");
    seed_tombstones(&fixture, keep + 5).await;
    let seeded_at = Timestamp::from_unix_millis(1000).expect("timestamp");
    let young = seeded_at.checked_add(TOMBSTONE_KEEP_AGE).expect("in range");
    let floor = fixture
        .store
        .prune_tombstones(TombstoneRetention::at(young))
        .await
        .expect("prune");
    assert_eq!(floor.get(), 0);
    assert_eq!(fixture.master().await.parts().tombstone_floor, floor);
}

#[tokio::test]
async fn pruning_with_few_tombstones_changes_nothing_and_needs_a_master() {
    let fixture = Fixture::new().await;
    seed_tombstones(&fixture, 3).await;
    let floor = fixture
        .store
        .prune_tombstones(TombstoneRetention::at(at(0)))
        .await
        .expect("prune");
    assert_eq!(floor.get(), 0);

    let empty = Fixture::empty().await;
    assert_eq!(
        kind_of(
            empty
                .store
                .prune_tombstones(TombstoneRetention::at(at(0)))
                .await
        ),
        ErrorKind::NotFound {
            entity: CatalogEntity::Master
        }
    );
}

#[tokio::test]
async fn the_head_only_moves_forward_across_writes() {
    let fixture = Fixture::new().await;
    let start = fixture.head().await;
    assert_eq!(start, 0);
    let project = fixture.project(1).await;
    assert_eq!(project.change_seq.get(), 1);
    let entry = fixture.session(project.project_id, 5).await;
    assert_eq!(
        entry.parts().change_seq.get(),
        3,
        "tx1 and tx2 each took one"
    );
    assert_eq!(fixture.head().await, 3);
}
