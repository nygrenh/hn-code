//! `rebuild_projections`: the head mismatch path of an opening actor.
use event_records::{EventSeq, FinishReason};
use session::{
    CompletionPath, ErrorReason, SessionDb, SessionEntity, SessionSnapshot, SessionStatus,
};
use work_queue::FailureClass;

use crate::{
    roots::{KEEP, WHOLE},
    support::{Fixture, assert_corrupt},
};

/// A snapshot with the one field a rebuild is meant to move.
pub fn comparable(mut snapshot: SessionSnapshot) -> SessionSnapshot {
    snapshot.summary.summary_version = 0;
    snapshot
}

/// Every column of the stored summary runs, in the order they started.
pub async fn summary_rows(fixture: &Fixture) -> Vec<String> {
    let raw = fixture.raw().await;
    let rows = sqlx::query_scalar!(
        r#"SELECT json_array(hex(summary_id), hex(item_id), hex(at_turn_id), before_round, cause, focus,
             hex(choice_id), prompt_version, hex(profile_id), provider_kind, model, tokens_before,
             state, failure, failure_message, method, requests, usage_input, usage_output,
             usage_reasoning, usage_cache_read, usage_cache_write, usage_cost, usage_upstream_cost,
             served_model, served_provider, latency_ms, started_seq, ended_seq) AS "row!: String"
           FROM context_summaries ORDER BY started_seq"#
    )
    .fetch_all(raw.pool())
    .await
    .expect("rows");
    raw.close().await;
    rows
}

/// Asserts that a rebuild changes nothing readable but the version.
pub async fn assert_rebuild_matches(fixture: &Fixture) {
    let before = fixture.db.load().await.expect("load");
    let turns: Vec<_> = before.turns.iter().map(|turn| turn.turn_id).collect();
    let summaries = summary_rows(fixture).await;
    let mut views = Vec::new();
    for turn in &turns {
        views.push(
            fixture
                .db
                .read_context(*turn, WHOLE, KEEP)
                .await
                .expect("view"),
        );
    }
    let summary = fixture
        .db
        .rebuild_projections(&fixture.lease)
        .await
        .expect("rebuild");
    assert_eq!(summary.summary_version, before.summary.summary_version + 1);
    let after = fixture.db.load().await.expect("load");
    assert_eq!(after.summary, summary);
    assert_eq!(comparable(after), comparable(before));
    assert_eq!(summary_rows(fixture).await, summaries);
    for (turn, view) in turns.iter().zip(&views) {
        assert_eq!(
            &fixture
                .db
                .read_context(*turn, WHOLE, KEEP)
                .await
                .expect("view"),
            view
        );
    }
}

#[tokio::test]
async fn a_head_behind_the_last_event_is_found_and_rebuilt() {
    let mut fixture = Fixture::new().await;
    let (item, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    fixture
        .close_round(turn, round, FinishReason::EndTurn)
        .await;
    fixture.complete(item, CompletionPath::Completed).await;
    let expected = fixture.db.load().await.expect("load");
    let raw = fixture.raw().await;
    sqlx::query!("UPDATE session_state SET head_seq = 1, title = 'stale'")
        .execute(raw.pool())
        .await
        .expect("tamper");
    sqlx::query!("UPDATE turns SET rounds = 0")
        .execute(raw.pool())
        .await
        .expect("tamper");

    let chain = fixture.db.verify_chain().await.expect("verify");
    let stale = fixture.db.load().await.expect("load");
    assert_ne!(
        stale.summary.head.seq(),
        chain.seq(),
        "the open check sees it"
    );

    let summary = fixture
        .db
        .rebuild_projections(&fixture.lease)
        .await
        .expect("rebuild");
    assert_eq!(summary.head, chain);
    assert_eq!(summary.title.as_str(), "");
    let after = fixture.db.load().await.expect("load");
    assert_eq!(comparable(after), comparable(expected));
}

#[tokio::test]
async fn rebuild_recomputes_the_error_status_from_rows() {
    let mut fixture = Fixture::new().await;
    let (item, _) = fixture.start_turn().await;
    fixture
        .complete(
            item,
            CompletionPath::Failed {
                class: FailureClass::Internal,
                message: None,
                detail: None,
            },
        )
        .await;
    let summary = fixture
        .db
        .rebuild_projections(&fixture.lease)
        .await
        .expect("rebuild");
    assert_eq!(summary.status, SessionStatus::Error(ErrorReason::Failed));
}

#[tokio::test]
async fn a_rebuild_mid_turn_matches_the_incremental_rows() {
    let mut fixture = Fixture::new().await;
    let (_, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    fixture.pending_approval(turn, round, 1).await;
    assert_rebuild_matches(&fixture).await;
}

#[tokio::test]
async fn a_rebuild_over_a_bad_event_is_corrupt_and_keeps_the_rows() {
    let mut fixture = Fixture::new().await;
    fixture.start_turn().await;
    let before = fixture.db.load().await.expect("load");
    let raw = fixture.raw().await;
    sqlx::query!("DROP TRIGGER events_append_only_u")
        .execute(raw.pool())
        .await
        .expect("drop trigger");
    sqlx::query!("UPDATE events SET occurred_at = occurred_at + 1 WHERE seq = 2")
        .execute(raw.pool())
        .await
        .expect("tamper");
    assert_corrupt(
        fixture.db.rebuild_projections(&fixture.lease).await,
        SessionEntity::Event,
    );
    assert_eq!(fixture.db.load().await.expect("load"), before);
    assert_corrupt(
        fixture.db.read_events(EventSeq::FIRST, 1 << 20).await,
        SessionEntity::Event,
    );
}
