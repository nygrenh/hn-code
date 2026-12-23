//! Commit preconditions (fence first, then `expected_head`) and attempt history reads.
use crate::support::read_effects;
use event_records::EventSeq;
use hn_code_session_sqlite::SqliteSessionStore;
use session::{ErrorKind, SessionDb, SessionStore};
use session::{SessionEntity, ToolDecision};
use work_queue::AttemptState;

use crate::support::{Fixture, at, instance, kind_of, turn_payload};

#[tokio::test]
async fn the_older_of_two_instances_loses_its_fence_and_changes_nothing() {
    let mut fixture = Fixture::new().await;
    fixture.enqueue(turn_payload()).await;
    let before = fixture.db.load().await.expect("load");

    let second = SqliteSessionStore::new()
        .open(&fixture.path, session::OpenMode::Writer)
        .await
        .expect("second instance");
    let newer = second.acquire(instance(2), at(50)).await.expect("acquire");
    assert_eq!(newer.fence().get(), fixture.lease.fence().get() + 1);

    let item = fixture.item_id();
    let by = fixture.by();
    let plan = fixture
        .session
        .set_title(
            item,
            work_queue::Title::new("late").unwrap(),
            by,
            None,
            &mut fixture.ids,
        )
        .unwrap();
    let error = fixture.commit_err(plan).await;
    assert_eq!(error.kind(), ErrorKind::FenceLost);

    assert_eq!(fixture.db.load().await.expect("load"), before);
    assert_eq!(
        fixture.db.work_item(item).await.expect("read"),
        None,
        "the stale commit wrote no row"
    );
    assert_eq!(
        kind_of(fixture.db.rebuild_projections(&fixture.lease).await),
        ErrorKind::FenceLost
    );
    assert_eq!(
        kind_of(fixture.db.close_clean(&fixture.lease).await),
        ErrorKind::FenceLost
    );
    assert_eq!(
        second
            .read_events(EventSeq::FIRST, 1 << 20)
            .await
            .unwrap()
            .next,
        None
    );
}

#[tokio::test]
async fn a_moved_head_is_a_conflict_and_changes_nothing() {
    let mut fixture = Fixture::new().await;
    let item = fixture.item_id();
    let by = fixture.by();
    let title = work_queue::Title::new("one").unwrap();
    let stale = fixture
        .session
        .set_title(item, title.clone(), by, None, &mut fixture.ids)
        .unwrap();
    let other = fixture.item_id();
    let plan = fixture
        .session
        .set_title(other, title, by, None, &mut fixture.ids)
        .unwrap();
    fixture.commit(plan).await;
    let before = fixture.db.load().await.expect("load");

    let error = fixture.commit_err(stale).await;
    assert!(matches!(
        error.kind(),
        ErrorKind::Conflict {
            entity: SessionEntity::Event,
            field: "head",
            ..
        }
    ));
    assert_eq!(fixture.db.load().await.expect("load"), before);
    assert_eq!(fixture.db.work_item(item).await.expect("read"), None);
}

#[tokio::test]
async fn a_stale_lease_loses_to_the_fence_before_the_head_is_compared() {
    let mut fixture = Fixture::new().await;
    let by = fixture.by();
    let item = fixture.item_id();
    let stale = fixture
        .session
        .set_title(
            item,
            work_queue::Title::new("one").unwrap(),
            by,
            None,
            &mut fixture.ids,
        )
        .unwrap();
    let item = fixture.item_id();
    let plan = fixture
        .session
        .set_title(
            item,
            work_queue::Title::new("two").unwrap(),
            by,
            None,
            &mut fixture.ids,
        )
        .unwrap();
    fixture.commit(plan).await;
    fixture
        .db
        .acquire(instance(2), at(50))
        .await
        .expect("acquire");
    assert_eq!(fixture.commit_err(stale).await.kind(), ErrorKind::FenceLost);
}

#[tokio::test]
async fn a_queue_only_commit_appends_no_event_and_keeps_the_head() {
    let mut fixture = Fixture::new().await;
    let head = fixture.db.verify_chain().await.expect("verify");
    fixture.enqueue(turn_payload()).await;
    assert_eq!(fixture.db.verify_chain().await.expect("verify"), head);
    assert_eq!(fixture.db.load().await.expect("load").summary.head, head);
    fixture.assert_reloads().await;
}

#[tokio::test]
async fn item_history_keeps_the_newest_attempts_in_start_order() {
    let mut fixture = Fixture::new().await;
    let item = fixture.enqueue(turn_payload()).await;
    let turn = fixture.claim(item).await;
    let round = fixture.open_round(turn).await;
    for byte in [81_u8, 82, 83] {
        let call = fixture
            .request_tool(turn, round, byte, read_effects(), ToolDecision::AutoAllowed)
            .await;
        fixture.start_tool(turn, call, byte).await;
    }
    let history = fixture.db.item_history(item, 2).await.expect("history");
    let numbers: Vec<u32> = history
        .attempts
        .iter()
        .map(|attempt| attempt.number)
        .collect();
    assert_eq!(numbers, [3, 4]);
    assert!(
        history.attempts.iter().all(
            |attempt| attempt.state() == AttemptState::Started && attempt.finished_at.is_none()
        )
    );
    assert!(history.linked.is_empty());
    let unknown = fixture
        .db
        .item_history(session::re_exports::ItemId::from_bytes([99; 16]), 32)
        .await
        .expect("history");
    assert_eq!(unknown, work_queue::ItemHistory::default());
}
