//! SQL backstops of `0002`: one violating insert per CHECK, plus the partial unique indexes.
use sqlx::SqliteConnection;

use crate::{
    schema_log::{CONSTRAINT_UNIQUE, assert_code, begin_deferred},
    support::empty_database,
};

table_row!(StateRow,
    "INSERT INTO session_state (singleton, head_seq, head_hash, title, title_source, mode, default_profile_id,
       approval_timeout_ms, active_leaf_turn_id, status, error_reason, last_activity_at, summary_version,
       policy_revision) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
    { singleton: i64, head_seq: i64, head_hash: Vec<u8>, title: String, title_source: String, mode: String,
      profile: Option<Vec<u8>>, timeout: Option<i64>, leaf: Option<Vec<u8>>, status: String,
      reason: Option<String>, activity: i64, version: i64, revision: i64 });

table_row!(RuleRow,
    "INSERT INTO allow_rules (rule_id, tool_name, effect, matcher, pattern, added_seq, removed_seq,
       added_by_kind, added_by_device) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    { id: Vec<u8>, tool: String, effect: String, matcher: String, pattern: String, added: i64,
      removed: Option<i64>, kind: String, device: Option<Vec<u8>> });

table_row!(TurnRow,
    "INSERT INTO turns (turn_id, item_id, supersedes_turn_id, origin, depth, state, profile_id, provider_kind,
       model, mode, failure_class, interrupted_effects, rounds, usage_cost, usage_upstream_cost, active_ms,
       started_seq, finished_seq, started_at, finished_at)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
    { id: Vec<u8>, item: Vec<u8>, supersedes: Option<Vec<u8>>, origin: String, depth: i64, state: String,
      profile: Option<Vec<u8>>, provider: String, model: String, mode: String, class: Option<String>,
      effects: Option<String>, rounds: i64, cost: Option<i64>, upstream_cost: Option<i64>,
      active: Option<i64>, started: i64, finished: Option<i64>, started_at: i64, finished_at: Option<i64> });

table_row!(MessageRow,
    "INSERT INTO messages (message_id, turn_id, item_id, origin, before_round, content_inline, content_blob,
       content_preview, content_len, seq) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    { id: Vec<u8>, turn: Vec<u8>, item: Vec<u8>, origin: String, before: i64, inline: Option<String>,
      blob: Option<Vec<u8>>, preview: Option<String>, len: i64, seq: i64 });

table_row!(AttachmentRow,
    "INSERT INTO message_attachments (message_id, ordinal, digest, name) VALUES (?1, ?2, ?3, ?4)",
    { message: Vec<u8>, ordinal: i64, digest: Vec<u8>, name: String });

table_row!(BlockRow,
    "INSERT INTO blocks (block_id, turn_id, round, ordinal, kind, state, partial, content_inline, content_blob,
       content_preview, content_len, started_seq, ended_seq) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
    { id: Vec<u8>, turn: Vec<u8>, round: i64, ordinal: i64, kind: String, state: String, partial: i64,
      inline: Option<String>, blob: Option<Vec<u8>>, preview: Option<String>, len: Option<i64>,
      started: i64, ended: Option<i64> });

table_row!(CallRow,
    "INSERT INTO model_calls (turn_id, round, profile_id, model, status, usage_input, usage_cost,
       usage_upstream_cost, latency_ms, first_event_ms, served_model, served_provider, replay_format,
       replay_inline, replay_blob, context_bytes, started_seq, completed_seq)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
    { turn: Vec<u8>, round: i64, profile: Vec<u8>, model: String, status: Option<String>, input: Option<i64>,
      cost: Option<i64>, upstream_cost: Option<i64>, latency: Option<i64>, first_event: Option<i64>,
      served_model: Option<String>, served_provider: Option<String>, replay_format: Option<String>,
      replay_inline: Option<String>, replay_blob: Option<Vec<u8>>, context: i64, started: i64,
      completed: Option<i64> });

table_row!(ToolRow,
    "INSERT INTO tool_calls (tool_call_id, turn_id, round, ordinal, provider_call_id, tool_name, effects, args_inline,
       args_blob, args_preview, decision, matched_rule, state, status, summary, output_preview, output_truncated,
       diff_blob, diff_files, diff_insertions, diff_deletions, duration_ms, requested_seq)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
    { id: Vec<u8>, turn: Vec<u8>, round: i64, ordinal: i64, provider: String, tool: String, effects: i64,
      inline: Option<String>, blob: Option<Vec<u8>>, preview: Option<String>, decision: String,
      rule: Option<Vec<u8>>, state: String, status: Option<String>, summary: Option<String>,
      output_preview: Option<String>, truncated: i64, diff: Option<Vec<u8>>, files: Option<i64>,
      insertions: Option<i64>, deletions: Option<i64>, duration: Option<i64>, requested: i64 });

table_row!(ApprovalRow,
    "INSERT INTO approvals (approval_id, item_id, turn_id, tool_call_id, tool_name, effects, args_preview, state,
       requested_at, timeout_at, requested_seq, resolved_seq, resolved_at, resolved_by_kind, resolved_by_device,
       deny_reason) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
    { id: Vec<u8>, item: Vec<u8>, turn: Vec<u8>, call: Vec<u8>, tool: String, effects: i64, preview: String,
      state: String, requested_at: i64, timeout_at: Option<i64>, requested: i64, resolved: Option<i64>,
      resolved_at: Option<i64>, kind: Option<String>, device: Option<Vec<u8>>, reason: Option<String> });

table_row!(WorkspaceRow,
    "INSERT INTO workspace (singleton, state, branch, base_revision, head_revision, prepared_seq)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    { singleton: i64, state: String, branch: Option<String>, base: Option<String>, head: Option<String>,
      prepared: Option<i64> });

table_row!(ActionRow,
    "INSERT INTO workspace_actions (item_id, action, attempt_id, outcome, failure_class, interrupted_effects,
       revision_before, revision_after, output_preview, diff_blob, diff_files, diff_insertions, diff_deletions,
       duration_ms, started_seq, finished_seq)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
    { item: Vec<u8>, action: String, attempt: Vec<u8>, outcome: Option<String>, class: Option<String>,
      effects: Option<String>, before: Option<String>, after: Option<String>, preview: Option<String>,
      diff: Option<Vec<u8>>, files: Option<i64>, insertions: Option<i64>, deletions: Option<i64>,
      duration: Option<i64>, started: i64, finished: Option<i64> });

fn turn_row(byte: u8) -> TurnRow {
    TurnRow {
        id: vec![byte; 16],
        item: vec![byte; 16],
        supersedes: None,
        origin: "new".to_owned(),
        depth: 0,
        state: "running".to_owned(),
        profile: None,
        provider: "openai".to_owned(),
        model: "gpt".to_owned(),
        mode: "agent".to_owned(),
        class: None,
        effects: None,
        rounds: 0,
        cost: None,
        upstream_cost: None,
        active: None,
        started: i64::from(byte),
        finished: None,
        started_at: 0,
        finished_at: None,
    }
}

fn approval_row(byte: u8) -> ApprovalRow {
    ApprovalRow {
        id: vec![byte; 16],
        item: vec![9; 16],
        turn: vec![9; 16],
        call: vec![byte; 16],
        tool: "edit".to_owned(),
        effects: 2,
        preview: "{}".to_owned(),
        state: "pending".to_owned(),
        requested_at: 0,
        timeout_at: None,
        requested: i64::from(byte),
        resolved: None,
        resolved_at: None,
        kind: None,
        device: None,
        reason: None,
    }
}

#[tokio::test]
async fn session_state_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, StateRow {
        singleton: 1,
        head_seq: 1,
        head_hash: vec![1; 32],
        title: String::new(),
        title_source: "none".to_owned(),
        mode: "ask".to_owned(),
        profile: None,
        timeout: None,
        leaf: None,
        status: "idle".to_owned(),
        reason: None,
        activity: 0,
        version: 1,
        revision: 1,
    }, [
        "second singleton" => |row| row.singleton = 2,
        "head zero" => |row| row.head_seq = 0,
        "hash length" => |row| row.head_hash = vec![1; 16],
        "title too long" => |row| row.title = "x".repeat(201),
        "title source" => |row| row.title_source = "other".to_owned(),
        "mode" => |row| row.mode = "yolo".to_owned(),
        "profile length" => |row| row.profile = Some(vec![1; 15]),
        "timeout below the domain range" => |row| row.timeout = Some(29_999),
        "timeout above the domain range" => |row| row.timeout = Some(86_400_001),
        "status" => |row| row.status = "busy".to_owned(),
        "error without a reason" => |row| row.status = "error".to_owned(),
        "reason without an error" => |row| row.reason = Some("failed".to_owned()),
        "bad reason" => |row| { row.status = "error".to_owned(); row.reason = Some("oops".to_owned()); },
        "negative activity" => |row| row.activity = -1,
        "version zero" => |row| row.version = 0,
        "policy revision zero" => |row| row.revision = 0,
    ]);
}

#[tokio::test]
async fn allow_rules_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, RuleRow {
        id: vec![1; 16],
        tool: "*".to_owned(),
        effect: "network".to_owned(),
        matcher: "any".to_owned(),
        pattern: String::new(),
        added: 1,
        removed: None,
        kind: "master".to_owned(),
        device: None,
    }, [
        "id length" => |row| row.id = vec![1; 15],
        "empty tool" => |row| row.tool = String::new(),
        "long tool" => |row| row.tool = "x".repeat(65),
        "effect" => |row| row.effect = "fly".to_owned(),
        "matcher" => |row| row.matcher = "regex".to_owned(),
        "any with a pattern" => |row| row.pattern = "x".to_owned(),
        "glob without a pattern" => |row| row.matcher = "path_glob".to_owned(),
        "long pattern" => |row| { row.matcher = "path_glob".to_owned(); row.pattern = "x".repeat(513); },
        "actor" => |row| row.kind = "robot".to_owned(),
        "device without its id" => |row| row.kind = "device".to_owned(),
    ]);
}

#[tokio::test]
async fn turns_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, turn_row(1), [
        "id length" => |row| row.id = vec![1; 15],
        "origin" => |row| row.origin = "other".to_owned(),
        "new that supersedes" => |row| row.supersedes = Some(vec![2; 16]),
        "regenerate without supersedes" => |row| row.origin = "regenerate".to_owned(),
        "negative depth" => |row| row.depth = -1,
        "state" => |row| row.state = "paused".to_owned(),
        "profile length" => |row| row.profile = Some(vec![1; 15]),
        "provider too long" => |row| row.provider = "x".repeat(33),
        "model too long" => |row| row.model = "x".repeat(129),
        "mode" => |row| row.mode = "yolo".to_owned(),
        "failed without class" => |row| { row.state = "failed".to_owned(); row.finished = Some(2); },
        "class without failed" => |row| row.class = Some("internal".to_owned()),
        "interrupted without effects" => |row| { row.state = "interrupted".to_owned(); row.finished = Some(2); },
        "effects without interrupted" => |row| row.effects = Some("none".to_owned()),
        "bad effects" => |row| { row.state = "interrupted".to_owned(); row.finished = Some(2); row.effects = Some("maybe".to_owned()); },
        "negative rounds" => |row| row.rounds = -1,
        "negative cost" => |row| row.cost = Some(-1),
        "negative upstream cost" => |row| row.upstream_cost = Some(-1),
        "negative active" => |row| row.active = Some(-1),
        "running with a finish" => |row| row.finished = Some(2),
        "finished without a finish" => |row| row.state = "completed".to_owned(),
        "negative started_at" => |row| row.started_at = -1,
        "negative finished_at" => |row| row.finished_at = Some(-1),
    ]);
}

#[tokio::test]
async fn two_running_turns_are_refused() {
    let (db, _dir) = empty_database().await;
    let mut tx = begin_deferred(&db).await;
    turn_row(1).insert(&mut tx).await.expect("first turn");
    assert_code(
        turn_row(2).insert(&mut tx).await,
        CONSTRAINT_UNIQUE,
        "second running turn",
    );
    tx.rollback().await.expect("rollback");
}

#[tokio::test]
async fn messages_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, MessageRow {
        id: vec![1; 16],
        turn: vec![2; 16],
        item: vec![3; 16],
        origin: "user".to_owned(),
        before: 0,
        inline: Some("hello".to_owned()),
        blob: None,
        preview: None,
        len: 5,
        seq: 1,
    }, [
        "id length" => |row| row.id = vec![1; 15],
        "origin" => |row| row.origin = "system".to_owned(),
        "negative round" => |row| row.before = -1,
        "inline too long" => |row| row.inline = Some("x".repeat(24_577)),
        "inline and blob both set" => |row| { row.blob = Some(vec![4; 32]); row.preview = Some("h".to_owned()); },
        "neither inline nor blob" => |row| row.inline = None,
        "preview without blob" => |row| row.preview = Some("h".to_owned()),
        "blob without preview" => |row| { row.inline = None; row.blob = Some(vec![4; 32]); },
        "preview too long" => |row| { row.inline = None; row.blob = Some(vec![4; 32]); row.preview = Some("x".repeat(2049)); },
        "negative length" => |row| row.len = -1,
    ]);
    assert_violations!(&db, AttachmentRow {
        message: vec![1; 16],
        ordinal: 0,
        digest: vec![4; 32],
        name: "a.txt".to_owned(),
    }, [
        "ordinal too large" => |row| row.ordinal = 16,
        "negative ordinal" => |row| row.ordinal = -1,
        "empty name" => |row| row.name = String::new(),
        "long name" => |row| row.name = "x".repeat(256),
    ]);
}

#[tokio::test]
async fn blocks_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, BlockRow {
        id: vec![1; 16],
        turn: vec![2; 16],
        round: 1,
        ordinal: 0,
        kind: "text".to_owned(),
        state: "open".to_owned(),
        partial: 0,
        inline: None,
        blob: None,
        preview: None,
        len: None,
        started: 1,
        ended: None,
    }, [
        "id length" => |row| row.id = vec![1; 15],
        "round zero" => |row| row.round = 0,
        "negative ordinal" => |row| row.ordinal = -1,
        "kind" => |row| row.kind = "image".to_owned(),
        "state" => |row| row.state = "paused".to_owned(),
        "partial" => |row| row.partial = 2,
        "open with content" => |row| row.inline = Some("x".to_owned()),
        "completed without content" => |row| { row.state = "completed".to_owned(); row.ended = Some(2); },
        "content inline and blob both set" => |row| {
            row.state = "completed".to_owned();
            row.ended = Some(2);
            row.inline = Some("x".to_owned());
            row.blob = Some(vec![4; 32]);
            row.preview = Some("x".to_owned());
        },
        "blob without preview" => |row| { row.state = "completed".to_owned(); row.ended = Some(2); row.blob = Some(vec![4; 32]); },
        "open with an end" => |row| row.ended = Some(2),
        "aborted without an end" => |row| row.state = "aborted".to_owned(),
        "negative length" => |row| row.len = Some(-1),
    ]);
}

#[tokio::test]
async fn model_calls_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, CallRow {
        turn: vec![1; 16],
        round: 1,
        profile: vec![2; 16],
        model: "gpt".to_owned(),
        status: None,
        input: None,
        cost: None,
        upstream_cost: None,
        latency: None,
        first_event: None,
        served_model: None,
        served_provider: None,
        replay_format: None,
        replay_inline: None,
        replay_blob: None,
        context: 0,
        started: 1,
        completed: None,
    }, [
        "round zero" => |row| row.round = 0,
        "profile length" => |row| row.profile = vec![2; 15],
        "model too long" => |row| row.model = "x".repeat(129),
        "bad status" => |row| { row.status = Some("meh".to_owned()); row.completed = Some(2); },
        "status without an end" => |row| row.status = Some("ok".to_owned()),
        "end without a status" => |row| row.completed = Some(2),
        "negative latency" => |row| row.latency = Some(-1),
        "negative first event" => |row| row.first_event = Some(-1),
        "negative context" => |row| row.context = -1,
        "cost without usage" => |row| row.cost = Some(1),
        "upstream cost without usage" => |row| row.upstream_cost = Some(1),
        "negative cost" => |row| { row.input = Some(0); row.cost = Some(-1); },
        "negative upstream cost" => |row| { row.input = Some(0); row.upstream_cost = Some(-1); },
        "served model while open" => |row| row.served_model = Some("m".to_owned()),
        "served provider while open" => |row| row.served_provider = Some("p".to_owned()),
        "replay while open" => |row| {
            row.replay_format = Some("f".to_owned());
            row.replay_inline = Some("[]".to_owned());
        },
    ]);
    let completed = || CallRow {
        turn: vec![1; 16],
        round: 1,
        profile: vec![2; 16],
        model: "gpt".to_owned(),
        status: Some("ok".to_owned()),
        input: Some(0),
        cost: Some(1),
        upstream_cost: Some(2),
        latency: None,
        first_event: None,
        served_model: Some("x".repeat(128)),
        served_provider: Some("x".repeat(64)),
        replay_format: Some("f".to_owned()),
        replay_inline: Some("[]".to_owned()),
        replay_blob: None,
        context: 0,
        started: 1,
        completed: Some(2),
    };
    assert_violations!(&db, completed(), [
        "served model too long" => |row| row.served_model = Some("x".repeat(129)),
        "served provider too long" => |row| row.served_provider = Some("x".repeat(65)),
        "empty replay format" => |row| row.replay_format = Some(String::new()),
        "replay format too long" => |row| row.replay_format = Some("x".repeat(65)),
        "replay inline too long" => |row| row.replay_inline = Some("x".repeat(16_385)),
        "both replay bodies" => |row| row.replay_blob = Some(vec![3; 32]),
        "replay format without a body" => |row| row.replay_inline = None,
        "replay body without a format" => |row| row.replay_format = None,
    ]);
}

#[tokio::test]
async fn tool_calls_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, ToolRow {
        id: vec![1; 16],
        turn: vec![2; 16],
        round: 1,
        ordinal: 0,
        provider: "call".to_owned(),
        tool: "edit".to_owned(),
        effects: 1,
        inline: Some("{}".to_owned()),
        blob: None,
        preview: None,
        decision: "auto_allowed".to_owned(),
        rule: None,
        state: "requested".to_owned(),
        status: None,
        summary: None,
        output_preview: None,
        truncated: 0,
        diff: None,
        files: None,
        insertions: None,
        deletions: None,
        duration: None,
        requested: 1,
    }, [
        "id length" => |row| row.id = vec![1; 15],
        "round zero" => |row| row.round = 0,
        "negative ordinal" => |row| row.ordinal = -1,
        "provider id too long" => |row| row.provider = "x".repeat(129),
        "empty tool" => |row| row.tool = String::new(),
        "effects too large" => |row| row.effects = 4_294_967_296,
        "args too long" => |row| row.inline = Some("x".repeat(16_385)),
        "args inline and blob" => |row| { row.blob = Some(vec![3; 32]); row.preview = Some("x".to_owned()); },
        "no args" => |row| row.inline = None,
        "blob args without preview" => |row| { row.inline = None; row.blob = Some(vec![3; 32]); },
        "decision" => |row| row.decision = "maybe".to_owned(),
        "rule_allowed without a rule" => |row| row.decision = "rule_allowed".to_owned(),
        "rule without rule_allowed" => |row| row.rule = Some(vec![4; 16]),
        "state" => |row| row.state = "paused".to_owned(),
        "bad status" => |row| { row.state = "completed".to_owned(); row.status = Some("meh".to_owned()); },
        "completed without status" => |row| row.state = "completed".to_owned(),
        "status without completed" => |row| row.status = Some("ok".to_owned()),
        "summary too long" => |row| row.summary = Some("x".repeat(4097)),
        "output preview too long" => |row| row.output_preview = Some("x".repeat(4097)),
        "truncated" => |row| row.truncated = 2,
        "diff blob without counts" => |row| row.diff = Some(vec![3; 32]),
        "diff counts without blob" => |row| row.files = Some(1),
        "insertions without blob" => |row| row.insertions = Some(1),
        "deletions without blob" => |row| row.deletions = Some(1),
        "negative duration" => |row| row.duration = Some(-1),
    ]);
}

#[tokio::test]
async fn approvals_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, approval_row(1), [
        "id length" => |row| row.id = vec![1; 15],
        "empty tool" => |row| row.tool = String::new(),
        "effects too large" => |row| row.effects = 4_294_967_296,
        "preview too long" => |row| row.preview = "x".repeat(2049),
        "state" => |row| row.state = "maybe".to_owned(),
        "negative requested_at" => |row| row.requested_at = -1,
        "negative timeout" => |row| row.timeout_at = Some(-1),
        "resolved without its event" => |row| row.state = "denied".to_owned(),
        "pending with an event" => |row| { row.resolved = Some(2); row.kind = Some("master".to_owned()); row.resolved_at = Some(1); },
        "event without an actor" => |row| { row.state = "denied".to_owned(); row.resolved = Some(2); row.resolved_at = Some(1); },
        "event without a time" => |row| { row.state = "denied".to_owned(); row.resolved = Some(2); row.kind = Some("master".to_owned()); },
        "bad actor" => |row| { row.state = "denied".to_owned(); row.resolved = Some(2); row.resolved_at = Some(1); row.kind = Some("robot".to_owned()); },
        "device id without device" => |row| row.device = Some(vec![1; 32]),
        "reason too long" => |row| row.reason = Some("x".repeat(513)),
    ]);
}

#[tokio::test]
async fn two_pending_approvals_for_one_item_are_refused() {
    let (db, _dir) = empty_database().await;
    let mut tx = begin_deferred(&db).await;
    approval_row(1).insert(&mut tx).await.expect("first");
    assert_code(
        approval_row(2).insert(&mut tx).await,
        CONSTRAINT_UNIQUE,
        "second pending approval",
    );
    tx.rollback().await.expect("rollback");
}

#[tokio::test]
async fn workspace_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, WorkspaceRow {
        singleton: 1,
        state: "prepared".to_owned(),
        branch: Some("hn-code/x".to_owned()),
        base: Some("a".repeat(40)),
        head: None,
        prepared: Some(1),
    }, [
        "second singleton" => |row| row.singleton = 2,
        "state" => |row| row.state = "gone".to_owned(),
        "branch too long" => |row| row.branch = Some("x".repeat(256)),
        "base length" => |row| row.base = Some("a".repeat(39)),
        "base not hex" => |row| row.base = Some("g".repeat(40)),
        "head length" => |row| row.head = Some("a".repeat(39)),
        "head upper case" => |row| row.head = Some("A".repeat(40)),
        "prepared without branch" => |row| row.branch = None,
        "prepared without base" => |row| row.base = None,
        "prepared without its event" => |row| row.prepared = None,
        "absent with values" => |row| row.state = "absent".to_owned(),
    ]);
}

#[tokio::test]
async fn workspace_actions_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, ActionRow {
        item: vec![1; 16],
        action: "commit".to_owned(),
        attempt: vec![2; 16],
        outcome: None,
        class: None,
        effects: None,
        before: None,
        after: None,
        preview: None,
        diff: None,
        files: None,
        insertions: None,
        deletions: None,
        duration: None,
        started: 1,
        finished: None,
    }, [
        "action" => |row| row.action = "push".to_owned(),
        "bad outcome" => |row| { row.outcome = Some("meh".to_owned()); row.finished = Some(2); },
        "outcome without its event" => |row| row.outcome = Some("succeeded".to_owned()),
        "event without an outcome" => |row| row.finished = Some(2),
        "failed without class" => |row| { row.outcome = Some("failed".to_owned()); row.finished = Some(2); },
        "class without failed" => |row| row.class = Some("internal".to_owned()),
        "interrupted without effects" => |row| { row.outcome = Some("interrupted".to_owned()); row.finished = Some(2); },
        "effects without interrupted" => |row| row.effects = Some("none".to_owned()),
        "bad effects" => |row| { row.outcome = Some("interrupted".to_owned()); row.finished = Some(2); row.effects = Some("maybe".to_owned()); },
        "revision before" => |row| row.before = Some("xyz".to_owned()),
        "revision after" => |row| row.after = Some("xyz".to_owned()),
        "preview too long" => |row| row.preview = Some("x".repeat(4097)),
        "diff without counts" => |row| row.diff = Some(vec![3; 32]),
        "counts without diff" => |row| row.files = Some(1),
        "insertions without diff" => |row| row.insertions = Some(1),
        "deletions without diff" => |row| row.deletions = Some(1),
        "negative duration" => |row| row.duration = Some(-1),
    ]);
}
