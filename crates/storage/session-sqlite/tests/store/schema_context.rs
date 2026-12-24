//! SQL backstops of the context tables: plans, choices, summary runs and roots.
use sqlx::SqliteConnection;

use crate::{
    schema_log::{CONSTRAINT_CHECK, CONSTRAINT_UNIQUE, assert_code, begin_deferred},
    support::empty_database,
};

table_row!(PlanRow,
    "INSERT INTO plans (plan_id, turn_id, tool_call_id, revises_plan_id, title, body, proposed_seq)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    { id: Vec<u8>, turn: Vec<u8>, call: Vec<u8>, revises: Option<Vec<u8>>, title: String, body: String,
      proposed: i64 });

table_row!(DecisionRow,
    "INSERT INTO plan_decisions (decided_seq, plan_id, leaf_turn_id, decision, start, start_item_id,
       decided_by_kind, decided_by_device) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    { seq: i64, plan: Vec<u8>, leaf: Vec<u8>, decision: String, start: Option<String>, item: Option<Vec<u8>>,
      by_kind: String, by_device: Option<Vec<u8>> });

table_row!(ChoiceRow,
    "INSERT INTO summary_choices (choice_id, item_id, leaf_turn_id, base_root_id, old_profile_id,
       old_provider_kind, old_model, new_profile_id, new_provider_kind, new_model, conversation_tokens,
       limit_tokens, evidence, state, withdrawn_reason, resolved_by_kind, resolved_by_device, asked_seq,
       resolved_seq)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
    { id: Vec<u8>, item: Vec<u8>, leaf: Vec<u8>, base: Option<Vec<u8>>, old_profile: Vec<u8>,
      old_provider: String, old_model: String, new_profile: Vec<u8>, new_provider: String,
      new_model: String, tokens: i64, limit: i64, evidence: String, state: String,
      withdrawn: Option<String>, by_kind: Option<String>, by_device: Option<Vec<u8>>, asked: i64,
      resolved: Option<i64> });

table_row!(SummaryRow,
    "INSERT INTO context_summaries (summary_id, item_id, at_turn_id, before_round, cause, focus, choice_id,
       prompt_version, profile_id, provider_kind, model, tokens_before, state, failure, failure_message,
       method, requests, usage_input, usage_output, usage_reasoning, usage_cache_read, usage_cache_write,
       usage_cost, usage_upstream_cost, served_model, served_provider, latency_ms, started_seq, ended_seq)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21,
       ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29)",
    { id: Vec<u8>, item: Vec<u8>, turn: Vec<u8>, before: Option<i64>, cause: String, focus: Option<String>,
      choice: Option<Vec<u8>>, version: i64, profile: Vec<u8>, provider: String, model: String, tokens: i64,
      state: String, failure: Option<String>, message: Option<String>, method: Option<String>,
      requests: Option<i64>, input: Option<i64>, output: Option<i64>, reasoning: Option<i64>,
      cache_read: Option<i64>, cache_write: Option<i64>, cost: Option<i64>, upstream_cost: Option<i64>,
      served_model: Option<String>, served_provider: Option<String>, latency: Option<i64>, started: i64,
      ended: Option<i64> });

table_row!(RootRow,
    "INSERT INTO context_roots (root_id, previous_root_id, at_turn_id, before_round, anchor_turn_id,
       anchor_round, seed, summary_id, plan_id, content_inline, content_blob, content_media_type,
       content_preview, content_len, created_seq, created_at)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
    { id: Vec<u8>, previous: Option<Vec<u8>>, turn: Vec<u8>, before: Option<i64>, anchor: Vec<u8>,
      after: Option<i64>, seed: String, summary: Option<Vec<u8>>, plan: Option<Vec<u8>>,
      inline: Option<String>, blob: Option<Vec<u8>>, media: Option<String>, preview: Option<String>,
      len: Option<i64>, created: i64, at: i64 });

table_row!(KeptRow,
    "INSERT INTO context_root_messages (root_id, ordinal, message_id, kept_bytes) VALUES (?1, ?2, ?3, ?4)",
    { root: Vec<u8>, ordinal: i64, message: Vec<u8>, bytes: Option<i64> });

fn id(byte: u8) -> Vec<u8> {
    vec![byte; 16]
}

fn some(text: &str) -> Option<String> {
    Some(text.to_owned())
}

fn plan_row() -> PlanRow {
    PlanRow {
        id: id(1),
        turn: id(2),
        call: id(3),
        revises: None,
        title: "t".to_owned(),
        body: "b".to_owned(),
        proposed: 1,
    }
}

/// A question answered by a device: the old model writes.
fn answered_choice() -> ChoiceRow {
    ChoiceRow {
        id: id(1),
        item: id(2),
        leaf: id(3),
        base: None,
        old_profile: id(4),
        old_provider: "x".to_owned(),
        old_model: "big".to_owned(),
        new_profile: id(5),
        new_provider: "x".to_owned(),
        new_model: "small".to_owned(),
        tokens: 200,
        limit: 30,
        evidence: "estimated".to_owned(),
        state: "old".to_owned(),
        withdrawn: None,
        by_kind: some("device"),
        by_device: Some(vec![7; 32]),
        asked: 1,
        resolved: Some(2),
    }
}

fn pending_choice() -> ChoiceRow {
    ChoiceRow {
        state: "pending".to_owned(),
        by_kind: None,
        by_device: None,
        resolved: None,
        ..answered_choice()
    }
}

fn completed_run() -> SummaryRow {
    SummaryRow {
        id: id(1),
        item: id(2),
        turn: id(3),
        before: None,
        cause: "command".to_owned(),
        focus: None,
        choice: None,
        version: 1,
        profile: id(4),
        provider: "x".to_owned(),
        model: "m".to_owned(),
        tokens: 9,
        state: "completed".to_owned(),
        failure: None,
        message: None,
        method: some("whole"),
        requests: Some(1),
        input: Some(1),
        output: Some(1),
        reasoning: Some(0),
        cache_read: Some(0),
        cache_write: Some(0),
        cost: None,
        upstream_cost: None,
        served_model: None,
        served_provider: None,
        latency: Some(1),
        started: 1,
        ended: Some(2),
    }
}

fn running_run() -> SummaryRow {
    SummaryRow {
        state: "running".to_owned(),
        method: None,
        requests: None,
        input: None,
        output: None,
        reasoning: None,
        cache_read: None,
        cache_write: None,
        latency: None,
        ended: None,
        ..completed_run()
    }
}

/// A summary made between turns that covers the whole turn it was made at.
fn summary_root() -> RootRow {
    RootRow {
        id: id(1),
        previous: None,
        turn: id(5),
        before: None,
        anchor: id(5),
        after: None,
        seed: "summary".to_owned(),
        summary: Some(id(6)),
        plan: None,
        inline: some("s"),
        blob: None,
        media: None,
        preview: None,
        len: Some(1),
        created: 1,
        at: 0,
    }
}

/// The root of a turn that carries out a plan without the conversation before it.
fn plan_root() -> RootRow {
    RootRow {
        before: Some(1),
        anchor: id(4),
        seed: "plan".to_owned(),
        summary: None,
        plan: Some(id(7)),
        inline: None,
        len: None,
        ..summary_root()
    }
}

#[tokio::test]
async fn plan_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, plan_row(), [
        "id length" => |row| row.id = vec![1; 15],
        "revises itself" => |row| row.revises = Some(row.id.clone()),
        "no title" => |row| row.title = String::new(),
        "title too long" => |row| row.title = "x".repeat(201),
        "no body" => |row| row.body = String::new(),
        "body too long" => |row| row.body = "x".repeat(24577),
    ]);
    assert_accepted!(&db, plan_row(), [
        "largest plan" => |row| { row.title = "x".repeat(200); row.body = "x".repeat(24576); },
        "a revision" => |row| row.revises = Some(id(9)),
    ]);
}

#[tokio::test]
async fn plan_decision_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    let accepted = || DecisionRow {
        seq: 1,
        plan: id(1),
        leaf: id(2),
        decision: "accepted".to_owned(),
        start: some("fresh"),
        item: Some(id(3)),
        by_kind: "device".to_owned(),
        by_device: Some(vec![7; 32]),
    };
    assert_violations!(&db, accepted(), [
        "decision" => |row| row.decision = "maybe".to_owned(),
        "start" => |row| row.start = some("later"),
        "accepted without a start" => |row| row.start = None,
        "accepted without its item" => |row| row.item = None,
        "rejected with a start" => |row| { row.decision = "rejected".to_owned(); row.item = None; },
        "rejected with an item" => |row| { row.decision = "rejected".to_owned(); row.start = None; },
        "actor" => |row| row.by_kind = "robot".to_owned(),
        "device without id" => |row| row.by_device = None,
        "device length" => |row| row.by_device = Some(vec![7; 16]),
    ]);
    assert_accepted!(&db, accepted(), [
        "rejected" => |row| { row.decision = "rejected".to_owned(); row.start = None; row.item = None; },
    ]);
}

#[tokio::test]
async fn summary_choice_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, answered_choice(), [
        "id length" => |row| row.id = vec![1; 15],
        "the same model twice" => |row| { row.new_profile = row.old_profile.clone(); row.new_model = row.old_model.clone(); },
        "it fits by estimate" => |row| row.limit = 300,
        "no tokens" => |row| row.tokens = 0,
        "no limit" => |row| row.limit = 0,
        "evidence" => |row| row.evidence = "felt".to_owned(),
        "state" => |row| row.state = "both".to_owned(),
        "answered without a time" => |row| { row.resolved = None; row.by_kind = None; row.by_device = None; },
        "answered without an author" => |row| { row.by_kind = None; row.by_device = None; },
        "device without id" => |row| row.by_device = None,
        "withdrawn without a reason" => |row| row.state = "withdrawn".to_owned(),
        "reason without a withdrawal" => |row| row.withdrawn = some("fits_now"),
        "withdrawn reason" => |row| { row.state = "withdrawn".to_owned(); row.withdrawn = some("bored"); },
    ]);
    assert_accepted!(&db, answered_choice(), [
        "refused although the estimate fits" => |row| { row.evidence = "refused".to_owned(); row.limit = 300; },
        "same profile, other model" => |row| row.new_profile = row.old_profile.clone(),
        "the message is gone" => |row| { row.state = "withdrawn".to_owned(); row.withdrawn = some("message_gone"); },
        "the model changed" => |row| { row.state = "withdrawn".to_owned(); row.withdrawn = some("model_changed"); },
        "the conversation changed" => |row| { row.state = "withdrawn".to_owned(); row.withdrawn = some("conversation_changed"); },
        "it fits now" => |row| { row.state = "withdrawn".to_owned(); row.withdrawn = some("fits_now"); },
    ]);
    assert_violations!(&db, pending_choice(), [
        "pending with an answer" => |row| { row.resolved = Some(2); row.by_kind = some("master"); },
    ]);
}

#[tokio::test]
async fn summary_run_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, completed_run(), [
        "id length" => |row| row.id = vec![1; 15],
        "cause" => |row| row.cause = "whim".to_owned(),
        "command inside a turn" => |row| row.before = Some(2),
        "automatic between turns" => |row| row.cause = "automatic".to_owned(),
        "overflow before round 1" => |row| { row.cause = "overflow".to_owned(); row.before = Some(1); },
        "round zero" => |row| { row.cause = "automatic".to_owned(); row.before = Some(0); },
        "focus on an automatic run" => |row| { row.cause = "automatic".to_owned(); row.before = Some(2); row.focus = some("f"); },
        "empty focus" => |row| row.focus = some(""),
        "focus too long" => |row| row.focus = Some("x".repeat(2049)),
        "prompt version" => |row| row.version = 0,
        "state" => |row| row.state = "paused".to_owned(),
        "method" => |row| row.method = some("guess"),
        "completed without a method" => |row| row.method = None,
        "completed without a request" => |row| row.requests = Some(0),
        "completed without an end" => |row| row.ended = None,
        "completed without input usage" => |row| row.input = None,
        "completed without output usage" => |row| row.output = None,
        "completed without reasoning usage" => |row| row.reasoning = None,
        "completed without cache reads" => |row| row.cache_read = None,
        "completed without cache writes" => |row| row.cache_write = None,
        "completed without a latency" => |row| row.latency = None,
        "completed with a failure" => |row| row.failure = some("internal"),
        "failed without a class" => |row| row.state = "failed".to_owned(),
        "message without a failure" => |row| row.message = some("m"),
        "message too long" => |row| { row.state = "failed".to_owned(); row.failure = some("internal"); row.message = Some("x".repeat(1025)); },
    ]);
    assert_accepted!(&db, completed_run(), [
        "automatic before round 1" => |row| { row.cause = "automatic".to_owned(); row.before = Some(1); },
        "overflow before round 2" => |row| { row.cause = "overflow".to_owned(); row.before = Some(2); },
        "failed before its first request" => |row| { row.state = "failed".to_owned(); row.failure = some("internal"); row.method = None; row.requests = Some(0); },
    ]);
    assert_violations!(&db, running_run(), [
        "running with an end" => |row| row.ended = Some(2),
        "running with a method" => |row| row.method = some("whole"),
        "running with output usage" => |row| row.output = Some(1),
        "running with a cost" => |row| row.cost = Some(1),
        "running with a served model" => |row| row.served_model = some("m"),
    ]);
}

#[tokio::test]
async fn context_root_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, summary_root(), [
        "id length" => |row| row.id = vec![1; 15],
        "follows itself" => |row| row.previous = Some(row.id.clone()),
        "round zero" => |row| { row.before = Some(0); row.anchor = id(4); },
        "covers its own turn from inside" => |row| row.before = Some(4),
        "covers up to its own round" => |row| { row.before = Some(4); row.after = Some(4); },
        "seed" => |row| row.seed = "guess".to_owned(),
        "summary without a run" => |row| row.summary = None,
        "summary without a text" => |row| row.inline = None,
        "summary without a length" => |row| row.len = None,
        "empty summary" => |row| row.len = Some(0),
        "two texts" => |row| { row.blob = Some(vec![8; 32]); row.media = some("text/plain"); row.preview = some("p"); },
        "text too long" => |row| row.inline = Some("x".repeat(24_577)),
        "blob without a media type" => |row| { row.inline = None; row.blob = Some(vec![8; 32]); row.preview = some("p"); },
        "blob without a preview" => |row| { row.inline = None; row.blob = Some(vec![8; 32]); row.media = some("text/plain"); },
    ]);
    assert_accepted!(&db, summary_root(), [
        "round of the last turn" => |row| row.after = Some(3),
        "round of an older turn" => |row| { row.anchor = id(4); row.after = Some(2); },
        "inside the turn" => |row| { row.before = Some(4); row.after = Some(2); },
        "before the first round" => |row| { row.before = Some(1); row.anchor = id(4); },
        "text in a blob" => |row| { row.inline = None; row.blob = Some(vec![8; 32]); row.media = some("text/plain"); row.preview = some("p"); },
        "beside a plan" => |row| row.plan = Some(id(7)),
    ]);
    assert_violations!(&db, plan_root(), [
        "plan root without a plan" => |row| row.plan = None,
        "plan root after round 1" => |row| row.before = Some(2),
        "plan root between turns" => |row| row.before = None,
        "plan root in a round" => |row| row.after = Some(1),
        "plan root with a run" => |row| row.summary = Some(id(6)),
        "plan root with a length" => |row| row.len = Some(1),
        "plan root with a text" => |row| row.inline = some("s"),
        "plan root with two texts" => |row| { row.inline = some("s"); row.blob = Some(vec![8; 32]); row.media = some("text/plain"); row.preview = some("p"); },
    ]);
    assert_violations!(&db, KeptRow { root: id(1), ordinal: 0, message: id(2), bytes: None }, [
        "negative ordinal" => |row| row.ordinal = -1,
        "too many messages" => |row| row.ordinal = 128,
        "nothing kept" => |row| row.bytes = Some(0),
    ]);
}

#[tokio::test]
async fn one_question_and_one_run_are_open_at_a_time() {
    let (db, _dir) = empty_database().await;
    let mut tx = begin_deferred(&db).await;
    answered_choice().insert(&mut tx).await.expect("answered");
    let mut choice = pending_choice();
    (choice.id, choice.asked) = (id(8), 8);
    choice.insert(&mut tx).await.expect("asked again");
    (choice.id, choice.asked) = (id(9), 9);
    assert_code(choice.insert(&mut tx).await, CONSTRAINT_UNIQUE, "two open");

    completed_run().insert(&mut tx).await.expect("completed");
    let mut run = running_run();
    (run.id, run.started) = (id(8), 8);
    run.insert(&mut tx).await.expect("running");
    (run.id, run.started) = (id(9), 9);
    assert_code(run.insert(&mut tx).await, CONSTRAINT_UNIQUE, "two running");
}

#[tokio::test]
async fn a_run_has_one_root_and_a_message_is_kept_once() {
    let (db, _dir) = empty_database().await;
    let mut tx = begin_deferred(&db).await;
    summary_root().insert(&mut tx).await.expect("first root");
    let mut root = summary_root();
    (root.id, root.created) = (id(2), 2);
    assert_code(root.insert(&mut tx).await, CONSTRAINT_UNIQUE, "same run");

    let mut kept = KeptRow {
        root: id(1),
        ordinal: 0,
        message: id(2),
        bytes: Some(5),
    };
    kept.insert(&mut tx).await.expect("kept");
    kept.ordinal = 1;
    assert_code(kept.insert(&mut tx).await, CONSTRAINT_UNIQUE, "kept twice");
}

#[tokio::test]
async fn a_hold_is_a_flag() {
    let (db, _dir) = empty_database().await;
    let mut tx = begin_deferred(&db).await;
    for (entry, exit) in [(2, 0), (0, 2)] {
        let result = sqlx::query!(
            "INSERT INTO turns (turn_id, item_id, origin, depth, state, provider_kind, model, mode,
               entry_hold, exit_hold, started_seq, started_at)
             VALUES (zeroblob(16), zeroblob(16), 'new', 0, 'running', 'x', 'm', 'agent', ?1, ?2, 1, 0)",
            entry,
            exit
        )
        .execute(&mut *tx)
        .await
        .map(drop);
        assert_code(result, CONSTRAINT_CHECK, "hold");
    }
}
