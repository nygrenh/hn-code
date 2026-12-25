//! Attention transitions, including a resolution that clears attention.
use catalog::{
    Actor, ApprovalOutcome, AttentionChange, AttentionDetail, AttentionEntry, AttentionState,
    CatalogEntity, ErrorKind, FeedCursor, FeedRead, IndexUpdate, IndexUpdateOutcome, MasterStore,
    Resolutions, ResolvedApproval, SessionStatus,
};
use id_base::{ApprovalId, SummaryChoiceId, TurnId};

use crate::support::{Fixture, at, kind_of, limit, session_id, summary};

fn approval() -> ApprovalId {
    ApprovalId::from_bytes([8; 16])
}

fn awaiting(version: i64) -> IndexUpdate {
    IndexUpdate::new(
        session_id(5),
        summary(
            5,
            version,
            SessionStatus::AwaitingApproval(approval(), std::num::NonZeroU32::MIN),
        ),
        AttentionChange::Set {
            state: AttentionState::AwaitingApproval {
                approval_id: approval(),
                turn_id: Some(turn()),
            },
            at: at(100),
            detail: Some(AttentionDetail::try_from(vec![1, 2, 3]).expect("detail")),
        },
        Resolutions::default(),
    )
    .expect("update")
}

async fn feed(fixture: &Fixture, cursor: FeedCursor) -> Vec<AttentionEntry> {
    match fixture
        .store
        .attention_feed_since(cursor, limit(16))
        .await
        .expect("feed")
    {
        FeedRead::Changes(page) => page.items,
        FeedRead::SnapshotRequired => panic!("unexpected snapshot"),
    }
}

fn resolved_to_none(version: i64, by: Actor) -> IndexUpdate {
    IndexUpdate::new(
        session_id(5),
        summary(5, version, SessionStatus::Running),
        AttentionChange::Set {
            state: AttentionState::None,
            at: at(200),
            detail: None,
        },
        Resolutions {
            approval: Some(ResolvedApproval {
                approval_id: approval(),
                outcome: ApprovalOutcome::Approved,
                by,
            }),
            ..Resolutions::default()
        },
    )
    .expect("update")
}

async fn setup() -> Fixture {
    let fixture = Fixture::new().await;
    let project = fixture.project(1).await;
    fixture.session(project.project_id, 5).await;
    fixture
}

fn turn() -> TurnId {
    TurnId::from_bytes([9; 16])
}

#[tokio::test]
async fn awaiting_approval_is_stored_with_its_seq_and_detail() {
    let fixture = setup().await;
    let outcome = fixture
        .store
        .apply_index_update(awaiting(2))
        .await
        .expect("apply");
    let IndexUpdateOutcome::Applied(seq) = outcome else {
        panic!("expected the update to apply");
    };
    let entries = feed(&fixture, FeedCursor::MIN).await;
    let entry = entries.first().expect("entry");
    assert_eq!(entry.session_id, session_id(5));
    assert_eq!(entry.record.seq, seq);
    assert_eq!(entry.record.at, at(100));
    assert_eq!(
        entry.record.state,
        AttentionState::AwaitingApproval {
            approval_id: approval(),
            turn_id: Some(turn())
        }
    );
    assert_eq!(
        entry.record.detail.as_ref().expect("detail").as_bytes(),
        [1, 2, 3]
    );
    assert!(entry.resolved.is_none());
}

#[tokio::test]
async fn a_resolution_to_none_stays_in_the_feed_but_leaves_the_list() {
    let fixture = setup().await;
    fixture
        .store
        .apply_index_update(awaiting(2))
        .await
        .expect("apply");
    let listed = fixture
        .store
        .list_attention(None, limit(8))
        .await
        .expect("list");
    assert_eq!(listed.items.len(), 1);
    let before = listed.items.first().expect("entry").record.seq;

    fixture
        .store
        .apply_index_update(resolved_to_none(3, Actor::Master))
        .await
        .expect("apply");
    let entries = feed(&fixture, FeedCursor::from(before)).await;
    let entry = entries.first().expect("the resolution is announced");
    assert_eq!(entry.record.state, AttentionState::None);
    assert!(entry.record.seq > before);
    assert_eq!(
        entry.resolved,
        Some(ResolvedApproval {
            approval_id: approval(),
            outcome: ApprovalOutcome::Approved,
            by: Actor::Master
        })
    );
    let stored = fixture.store.get_session(session_id(5)).await.expect("get");
    assert_eq!(stored.parts().summary.status, SessionStatus::Running);
    assert!(
        fixture
            .store
            .list_attention(None, limit(8))
            .await
            .expect("list")
            .items
            .is_empty(),
        "nothing is pending any more"
    );
}

#[tokio::test]
async fn resolved_by_a_device_round_trips_through_the_private_encoding() {
    let fixture = setup().await;
    let by = Actor::Device(id_base::DeviceId::from_bytes([44; 32]));
    fixture
        .store
        .apply_index_update(resolved_to_none(2, by))
        .await
        .expect("apply");
    let stored = fixture.store.get_session(session_id(5)).await.expect("get");
    assert_eq!(stored.parts().last_resolved.expect("resolved").by, by);
}

#[tokio::test]
async fn terminal_states_replace_attention_and_keep_the_last_resolution() {
    let fixture = setup().await;
    fixture
        .store
        .apply_index_update(resolved_to_none(2, Actor::Master))
        .await
        .expect("apply");
    let cases = [
        AttentionState::TurnFinished { turn_id: turn() },
        AttentionState::TurnFailed { turn_id: turn() },
        AttentionState::Interrupted { turn_id: None },
        AttentionState::Interrupted {
            turn_id: Some(turn()),
        },
    ];
    for (version, state) in (3_i64..).zip(cases) {
        let update = IndexUpdate::new(
            session_id(5),
            summary(5, version, SessionStatus::Idle),
            AttentionChange::Set {
                state,
                at: at(300),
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
        let entries = feed(&fixture, FeedCursor::MIN).await;
        let entry = entries.first().expect("entry");
        assert_eq!(entry.record.state, state);
        assert!(entry.resolved.is_some());
    }
}

#[tokio::test]
async fn keep_leaves_attention_and_its_seq_alone() {
    let fixture = setup().await;
    fixture
        .store
        .apply_index_update(awaiting(2))
        .await
        .expect("apply");
    let before = feed(&fixture, FeedCursor::MIN).await;
    let keep = IndexUpdate::new(
        session_id(5),
        summary(
            5,
            3,
            SessionStatus::AwaitingApproval(approval(), std::num::NonZeroU32::MIN),
        ),
        AttentionChange::Keep,
        Resolutions::default(),
    )
    .expect("update");
    fixture.store.apply_index_update(keep).await.expect("apply");
    assert_eq!(feed(&fixture, FeedCursor::MIN).await, before);
}

#[tokio::test]
async fn a_stale_update_does_not_change_attention() {
    let fixture = setup().await;
    fixture
        .store
        .apply_index_update(awaiting(5))
        .await
        .expect("apply");
    let before = feed(&fixture, FeedCursor::MIN).await;
    fixture
        .store
        .apply_index_update(resolved_to_none(4, Actor::Master))
        .await
        .expect("stale");
    assert_eq!(feed(&fixture, FeedCursor::MIN).await, before);
}

#[tokio::test]
async fn list_attention_pages_by_seq() {
    let fixture = Fixture::new().await;
    let project = fixture.project(1).await.project_id;
    for n in [5, 6, 7] {
        fixture.session(project, n).await;
        let update = IndexUpdate::new(
            session_id(n),
            summary(n, 2, SessionStatus::Idle),
            AttentionChange::Set {
                state: AttentionState::TurnFinished { turn_id: turn() },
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
    }
    let page = fixture
        .store
        .list_attention(None, limit(2))
        .await
        .expect("list");
    let ids: Vec<_> = page.items.iter().map(|entry| entry.session_id).collect();
    assert_eq!(ids, [session_id(5), session_id(6)]);
    let rest = fixture
        .store
        .list_attention(page.next, limit(2))
        .await
        .expect("list");
    let ids: Vec<_> = rest.items.iter().map(|entry| entry.session_id).collect();
    assert_eq!(ids, [session_id(7)]);
    assert!(rest.next.is_none());
}

#[tokio::test]
async fn a_malformed_resolver_encoding_is_corrupt() {
    let fixture = setup().await;
    fixture
        .store
        .apply_index_update(resolved_to_none(2, Actor::Master))
        .await
        .expect("apply");
    let raw = fixture.raw().await;
    sqlx::query!("UPDATE sessions SET last_resolved_by = x'0102'")
        .execute(raw.pool())
        .await
        .expect("tamper");
    assert_eq!(
        kind_of(fixture.store.get_session(session_id(5)).await),
        ErrorKind::Corrupt {
            entity: CatalogEntity::Session,
            detail: "last_resolved_by"
        }
    );
}

#[tokio::test]
async fn awaiting_attention_without_its_approval_id_is_corrupt() {
    let fixture = setup().await;
    fixture
        .store
        .apply_index_update(awaiting(2))
        .await
        .expect("apply");
    let raw = fixture.raw().await;
    sqlx::query!("UPDATE sessions SET attention_approval_id = NULL")
        .execute(raw.pool())
        .await
        .expect("tamper");
    assert_eq!(
        kind_of(fixture.store.get_session(session_id(5)).await),
        ErrorKind::Corrupt {
            entity: CatalogEntity::Session,
            detail: "attention_approval_id"
        }
    );
}

#[tokio::test]
async fn a_choice_is_stored_with_its_status_attention_and_end() {
    let fixture = setup().await;
    let choice_id = SummaryChoiceId::from_bytes([8; 16]);
    let nothing = Resolutions::default();
    let ended = Resolutions {
        choice: Some(choice_id),
        ..nothing
    };
    let waits = AttentionState::AwaitingChoice { choice_id };
    let cases = [
        (2, SessionStatus::AwaitingChoice(choice_id), waits, nothing),
        (3, SessionStatus::Queued, AttentionState::None, ended),
    ];
    for (version, status, state, resolved) in cases {
        let change = AttentionChange::Set {
            state,
            at: at(300),
            detail: None,
        };
        let summary = summary(5, version, status);
        let update = IndexUpdate::new(session_id(5), summary, change, resolved).expect("update");
        fixture
            .store
            .apply_index_update(update)
            .await
            .expect("apply");
        let stored = fixture.store.get_session(session_id(5)).await.expect("get");
        let parts = stored.parts();
        assert_eq!(parts.summary.status, status);
        assert_eq!(parts.last_resolved_choice, resolved.choice);
        let entries = feed(&fixture, FeedCursor::MIN).await;
        assert_eq!(entries.last().expect("entry").record.state, state);
    }
}
