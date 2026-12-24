//! Context starts of turns and requests through the store: read, write and rebuild.
use event_records::BoundedText;
use session::{
    AutoHold, CompletionPath, ContextStart, ModelCallStarted, Session, SessionDb,
    re_exports::{ContextRootId, TurnId},
};
use work_queue::{ItemPayload, QueueLimits, TurnPayload};

use crate::{
    rebuild::{assert_rebuild_matches, comparable},
    schema_log::begin_deferred,
    support::{Fixture, profile},
};

const ENTRY: ContextStart = ContextStart {
    root: Some(ContextRootId::from_bytes([0xa1; 16])),
    hold: AutoHold::None,
};
const EXIT: ContextStart = ContextStart {
    root: Some(ContextRootId::from_bytes([0xa2; 16])),
    hold: AutoHold::UntilFull,
};

/// Gives a finished turn two roots, written by hand, and reopens the session from its rows.
async fn summarised(fixture: &mut Fixture) -> TurnId {
    let (item, turn) = fixture.start_turn().await;
    fixture.complete(item, CompletionPath::Completed).await;
    let raw = fixture.raw().await;
    let mut tx = begin_deferred(&raw).await;
    let id = turn.as_bytes().to_vec();
    for (root, started) in [(ENTRY.root, 1_i64), (EXIT.root, 2)] {
        let root = root.expect("a root").as_bytes().to_vec();
        sqlx::query!(
            "INSERT INTO context_summaries (summary_id, item_id, at_turn_id, cause, prompt_version, profile_id,
               provider_kind, model, tokens_before, state, method, requests, usage_input, usage_output,
               usage_reasoning, usage_cache_read, usage_cache_write, latency_ms, started_seq, ended_seq)
             SELECT ?1, item_id, turn_id, 'command', 1, zeroblob(16), 'x', 'm', 9, 'completed', 'whole', 1, 1, 1,
               0, 0, 0, 1, ?3, ?3 FROM turns WHERE turn_id = ?2",
            root,
            id,
            started
        )
        .execute(&mut *tx)
        .await
        .expect("run");
        sqlx::query!(
            "INSERT INTO context_roots (root_id, at_turn_id, anchor_turn_id, seed, summary_id, content_inline,
               content_len, created_seq, created_at) VALUES (?1, ?2, ?2, 'summary', ?1, 's', 1, ?3, 0)",
            root,
            id,
            started
        )
        .execute(&mut *tx)
        .await
        .expect("root");
    }
    let (entry, exit) = (ENTRY.root.map(bytes), EXIT.root.map(bytes));
    sqlx::query!(
        "UPDATE turns SET entry_root_id = ?1, exit_root_id = ?2, exit_hold = 1 WHERE turn_id = ?3",
        entry,
        exit,
        id
    )
    .execute(&mut *tx)
    .await
    .expect("turn");
    tx.commit().await.expect("commit");
    raw.close().await;
    let snapshot = fixture.db.load().await.expect("load");
    fixture.session = Session::restore(snapshot, QueueLimits::default()).expect("restore");
    turn
}

fn bytes(root: ContextRootId) -> Vec<u8> {
    root.as_bytes().to_vec()
}

async fn starts(fixture: &Fixture, turn: TurnId) -> (ContextStart, ContextStart) {
    let snapshot = fixture.db.load().await.expect("load");
    let row = snapshot
        .turns
        .iter()
        .find(|row| row.turn_id == turn)
        .expect("the turn");
    (row.entry, row.exit)
}

#[tokio::test]
async fn roots_and_holds_are_stored_and_read_back() {
    let mut fixture = Fixture::new().await;
    let first = summarised(&mut fixture).await;
    assert_eq!(starts(&fixture, first).await, (ENTRY, EXIT));

    let (item, next) = fixture.start_turn().await;
    assert_eq!(starts(&fixture, next).await, (EXIT, EXIT));
    fixture
        .event(ModelCallStarted {
            turn_id: next,
            round: 1,
            profile_id: profile(),
            model: BoundedText::new("gpt").unwrap(),
            context_root_id: EXIT.root,
            context_bytes: 10,
            context_turns: 1,
        })
        .await;
    fixture.assert_reloads().await;
    let calls = fixture.db.load().await.expect("load").running;
    let calls = calls.expect("the running turn").model_calls;
    assert_eq!(calls[0].context_root_id, EXIT.root);
    fixture.complete(item, CompletionPath::Completed).await;

    let again = ItemPayload::Turn(TurnPayload::Regenerate { turn: first });
    let item = fixture.enqueue(again).await;
    let again = fixture.claim(item).await;
    assert_eq!(starts(&fixture, again).await, (ENTRY, ENTRY));
    fixture.assert_reloads().await;
}

#[tokio::test]
async fn a_rebuild_drops_context_rows_no_event_made() {
    let mut fixture = Fixture::new().await;
    let (item, _) = fixture.start_turn().await;
    fixture.complete(item, CompletionPath::Completed).await;
    summarised(&mut fixture).await;
    let raw = fixture.raw().await;
    let mut tx = begin_deferred(&raw).await;
    sqlx::query!(
        "INSERT INTO context_root_messages (root_id, ordinal, message_id)
         SELECT r.root_id, 0, m.message_id FROM context_roots r JOIN messages m ON m.turn_id = r.at_turn_id"
    )
    .execute(&mut *tx)
    .await
    .expect("kept message");
    sqlx::query!(
        "INSERT INTO summary_choices (choice_id, item_id, leaf_turn_id, old_profile_id, old_provider_kind,
           old_model, new_profile_id, new_provider_kind, new_model, conversation_tokens, limit_tokens, evidence,
           state, asked_seq)
         SELECT zeroblob(16), item_id, turn_id, zeroblob(16), 'x', 'a', zeroblob(16), 'x', 'b', 2, 1,
           'estimated', 'pending', 1 FROM turns LIMIT 1"
    )
    .execute(&mut *tx)
    .await
    .expect("choice");
    tx.commit().await.expect("commit");
    fixture
        .db
        .rebuild_projections(&fixture.lease)
        .await
        .expect("rebuild");
    let left = sqlx::query_scalar!(
        r#"SELECT (SELECT count(*) FROM context_roots) + (SELECT count(*) FROM context_summaries)
           + (SELECT count(*) FROM context_root_messages) + (SELECT count(*) FROM summary_choices)
           AS "left!: i64""#
    )
    .fetch_one(raw.pool())
    .await
    .expect("count");
    assert_eq!(left, 0);
    let rebuilt = fixture.db.load().await.expect("load");
    for turn in &rebuilt.turns {
        assert_eq!((turn.entry, turn.exit), Default::default());
    }
    assert_rebuild_matches(&fixture).await;
    let again = fixture.db.load().await.expect("load");
    assert_eq!(comparable(again), comparable(rebuilt));
}
