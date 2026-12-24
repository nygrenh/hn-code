//! SQL backstops of `0003` and `0004`: one violating insert per CHECK.
use sqlx::SqliteConnection;

use crate::support::empty_database;

table_row!(MetaRow,
    "INSERT INTO queue_meta (singleton, revision, next_change_seq, change_floor) VALUES (?1, ?2, ?3, ?4)",
    { singleton: i64, revision: i64, next: i64, floor: i64 });

table_row!(ItemRow,
    "INSERT INTO work_items (item_id, lane_kind, lane_key, kind, state, position, steer, profile_override, mode_override,
       item_revision, payload_bytes, submitted_by_kind, submitted_by_device, submitted_at, edited_by_kind, edited_by_device,
       edited_at, claimed_at, cancel_requested_at, finished_at, failure_class, failure_message, interrupted_effects,
       interrupt_reason, ended_by_kind, ended_by_device, delivered_turn_id, change_seq)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28)",
    { id: Vec<u8>, lane: String, key: String, kind: String, state: String, position: i64, steer: i64,
      profile: Option<Vec<u8>>, mode: Option<String>, revision: i64, bytes: i64, by_kind: String,
      by_device: Option<Vec<u8>>, at: i64, edited_kind: Option<String>, edited_device: Option<Vec<u8>>,
      edited_at: Option<i64>, claimed: Option<i64>, cancel: Option<i64>, finished: Option<i64>,
      class: Option<String>, message: Option<String>, effects: Option<String>, reason: Option<String>,
      ended_kind: Option<String>, ended_device: Option<Vec<u8>>, delivered: Option<Vec<u8>>, change: i64 });

table_row!(TurnPayloadRow,
    "INSERT INTO payload_turn (item_id, content_inline, content_blob, content_preview, content_len) VALUES (?1, ?2, ?3, ?4, ?5)",
    { id: Vec<u8>, inline: Option<String>, blob: Option<Vec<u8>>, preview: Option<String>, len: i64 });

table_row!(EditRow,
    "INSERT INTO payload_edit_and_resend (item_id, turn_id, content_inline, content_blob, content_preview, content_len)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    { id: Vec<u8>, turn: Vec<u8>, inline: Option<String>, blob: Option<Vec<u8>>, preview: Option<String>, len: i64 });

table_row!(PayloadAttachmentRow,
    "INSERT INTO payload_attachments (item_id, ordinal, digest, name, size, media_type) VALUES (?1, ?2, ?3, ?4, 1, 'text/plain')",
    { id: Vec<u8>, ordinal: i64, digest: Vec<u8>, name: String });

table_row!(PolicyRow,
    "INSERT INTO payload_set_policy (item_id, mode, default_profile, default_profile_id, approval_timeout, approval_timeout_ms)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    { id: Vec<u8>, mode: Option<String>, profile: String, profile_id: Option<Vec<u8>>, timeout: String,
      timeout_ms: Option<i64> });

table_row!(PolicyRuleRow,
    "INSERT INTO payload_set_policy_rules (item_id, ordinal, op, tool_name, effect, matcher, pattern, rule_id)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    { id: Vec<u8>, ordinal: i64, op: String, tool: Option<String>, effect: Option<String>,
      matcher: Option<String>, pattern: Option<String>, rule: Option<Vec<u8>> });

table_row!(ExecuteRow,
    "INSERT INTO payload_execute (item_id, argv, cwd, timeout_ms) VALUES (?1, ?2, ?3, ?4)",
    { id: Vec<u8>, argv: Vec<u8>, cwd: String, timeout: i64 });

table_row!(TitleRow, "INSERT INTO payload_set_title (item_id, title) VALUES (?1, ?2)",
    { id: Vec<u8>, title: String });

table_row!(StopRow, "INSERT INTO payload_stop (item_id, scope, target_item_id) VALUES (?1, ?2, ?3)",
    { id: Vec<u8>, scope: String, target: Option<Vec<u8>> });

table_row!(StopTargetRow,
    "INSERT INTO stop_targets (stop_item_id, target_item_id, prior_state, resulting_state) VALUES (?1, ?2, ?3, ?4)",
    { stop: Vec<u8>, target: Vec<u8>, prior: String, result: String });

table_row!(ResourceRow,
    "INSERT INTO work_item_resources (item_id, resource, resource_key, mode) VALUES (?1, ?2, ?3, ?4)",
    { id: Vec<u8>, resource: String, key: String, mode: String });

table_row!(ChangeRow,
    "INSERT INTO queue_changes (change_seq, item_id, change, item_revision, by_kind, by_device, at)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    { seq: i64, id: Vec<u8>, change: String, revision: i64, kind: String, device: Option<Vec<u8>>, at: i64 });

table_row!(AttemptRow,
    "INSERT INTO execution_attempts (attempt_id, item_id, tool_call_id, action, state, started_at, finished_at)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    { id: Vec<u8>, item: Vec<u8>, call: Option<Vec<u8>>, action: String, state: String, started: i64,
      finished: Option<i64> });

table_row!(IdempotencyRow,
    "INSERT INTO idempotency (actor_key, idempotency_key, command_kind, command_digest, result, created_at)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    { actor: Vec<u8>, key: Vec<u8>, kind: String, digest: Vec<u8>, result: Vec<u8>, created: i64 });

table_row!(BlobRow, "INSERT INTO blobs (digest, size, created_at) VALUES (?1, ?2, ?3)",
    { digest: Vec<u8>, size: i64, created: i64 });

table_row!(BlobRefRow, "INSERT INTO blob_refs (digest, holder_event_seq, holder_item_id) VALUES (?1, ?2, ?3)",
    { digest: Vec<u8>, event: Option<i64>, item: Option<Vec<u8>> });

fn queued_turn() -> ItemRow {
    ItemRow {
        id: vec![1; 16],
        lane: "turn".to_owned(),
        key: String::new(),
        kind: "turn".to_owned(),
        state: "queued".to_owned(),
        position: 1,
        steer: 0,
        profile: None,
        mode: None,
        revision: 1,
        bytes: 0,
        by_kind: "master".to_owned(),
        by_device: None,
        at: 0,
        edited_kind: None,
        edited_device: None,
        edited_at: None,
        claimed: None,
        cancel: None,
        finished: None,
        class: None,
        message: None,
        effects: None,
        reason: None,
        ended_kind: None,
        ended_device: None,
        delivered: None,
        change: 1,
    }
}

#[tokio::test]
async fn queue_meta_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, MetaRow { singleton: 1, revision: 0, next: 1, floor: 0 }, [
        "second singleton" => |row| row.singleton = 2,
        "negative revision" => |row| row.revision = -1,
        "next change zero" => |row| row.next = 0,
        "negative floor" => |row| row.floor = -1,
    ]);
}

#[tokio::test]
async fn work_items_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, queued_turn(), [
        "id length" => |row| row.id = vec![1; 15],
        "lane kind" => |row| row.lane = "fast".to_owned(),
        "key alphabet" => |row| row.key = "A!".to_owned(),
        "key too long" => |row| { row.lane = "background".to_owned(); row.kind = "generate_title".to_owned(); row.key = "x".repeat(65); },
        "keyed lane without a key" => |row| { row.lane = "background".to_owned(); row.kind = "generate_title".to_owned(); },
        "key on a keyless lane" => |row| row.key = "x".to_owned(),
        "lane and kind pair" => |row| row.kind = "commit".to_owned(),
        "unknown kind" => |row| row.kind = "other".to_owned(),
        "state" => |row| row.state = "paused".to_owned(),
        "control row not terminal" => |row| { row.lane = "control".to_owned(); row.kind = "stop".to_owned(); },
        "control row running" => |row| { row.lane = "control".to_owned(); row.kind = "set_title".to_owned(); row.state = "running".to_owned(); },
        "steer flag" => |row| row.steer = 2,
        "steer on non-turn" => |row| { row.kind = "regenerate".to_owned(); row.steer = 1; },
        "delivered without steer" => |row| {
            row.state = "delivered".to_owned();
            row.finished = Some(1);
            row.delivered = Some(vec![2; 16]);
        },
        "profile length" => |row| row.profile = Some(vec![1; 15]),
        "mode" => |row| row.mode = Some("yolo".to_owned()),
        "overrides on another kind" => |row| { row.kind = "set_policy".to_owned(); row.mode = Some("ask".to_owned()); },
        "revision zero" => |row| row.revision = 0,
        "payload too large" => |row| row.bytes = 8_388_609,
        "negative payload" => |row| row.bytes = -1,
        "submitted actor" => |row| row.by_kind = "robot".to_owned(),
        "submitted device without id" => |row| row.by_kind = "device".to_owned(),
        "negative submitted_at" => |row| row.at = -1,
        "edited at without actor" => |row| row.edited_at = Some(1),
        "edited actor without time" => |row| row.edited_kind = Some("master".to_owned()),
        "edited device without id" => |row| { row.edited_kind = Some("device".to_owned()); row.edited_at = Some(1); },
        "negative claimed_at" => |row| row.claimed = Some(-1),
        "negative cancel" => |row| row.cancel = Some(-1),
        "live with a finish" => |row| row.finished = Some(1),
        "terminal without a finish" => |row| row.state = "succeeded".to_owned(),
        "stopping without its request" => |row| row.state = "stopping".to_owned(),
        "failed without class" => |row| { row.state = "failed".to_owned(); row.finished = Some(1); },
        "class without failed" => |row| row.class = Some("internal".to_owned()),
        "message too long" => |row| { row.state = "failed".to_owned(); row.finished = Some(1); row.class = Some("internal".to_owned()); row.message = Some("x".repeat(1025)); },
        "interrupted without effects" => |row| { row.state = "interrupted".to_owned(); row.finished = Some(1); },
        "bad effects" => |row| { row.state = "interrupted".to_owned(); row.finished = Some(1); row.effects = Some("maybe".to_owned()); row.reason = Some("crash".to_owned()); },
        "effects without a reason" => |row| { row.state = "interrupted".to_owned(); row.finished = Some(1); row.effects = Some("none".to_owned()); },
        "bad reason" => |row| { row.state = "interrupted".to_owned(); row.finished = Some(1); row.effects = Some("none".to_owned()); row.reason = Some("meteor".to_owned()); },
        "stopped without an actor" => |row| { row.state = "stopped".to_owned(); row.finished = Some(1); },
        "cancelled without an actor" => |row| { row.state = "cancelled".to_owned(); row.finished = Some(1); },
        "actor on a live item" => |row| row.ended_kind = Some("master".to_owned()),
        "ended device without id" => |row| { row.state = "stopped".to_owned(); row.finished = Some(1); row.ended_kind = Some("device".to_owned()); },
        "delivered without a turn" => |row| { row.state = "delivered".to_owned(); row.finished = Some(1); row.steer = 1; },
        "turn without delivered" => |row| row.delivered = Some(vec![2; 16]),
    ]);
}

table_row!(SummariseRow, "INSERT INTO payload_summarise (item_id, focus) VALUES (?1, ?2)",
    { id: Vec<u8>, focus: Option<String> });

table_row!(CarryOutRow,
    "INSERT INTO payload_carry_out_plan (item_id, plan_id, leaf_turn_id, start, note) VALUES (?1, ?2, ?3, ?4, ?5)",
    { id: Vec<u8>, plan: Vec<u8>, leaf: Vec<u8>, start: String, note: Option<String> });

#[tokio::test]
async fn context_kinds_run_in_the_turn_lane() {
    let (db, _dir) = empty_database().await;
    assert_accepted!(&db, queued_turn(), [
        "summarise" => |row| row.kind = "summarise".to_owned(),
        "undo" => |row| row.kind = "select_context_root".to_owned(),
        "plan with a mode" => |row| { row.kind = "carry_out_plan".to_owned(); row.mode = Some("agent".to_owned()); },
    ]);
    assert_violations!(&db, queued_turn(), [
        "summarise with a mode" => |row| { row.kind = "summarise".to_owned(); row.mode = Some("agent".to_owned()); },
        "undo with a profile" => |row| { row.kind = "select_context_root".to_owned(); row.profile = Some(vec![1; 16]); },
        "summarise in the workspace lane" => |row| { row.lane = "workspace".to_owned(); row.kind = "summarise".to_owned(); },
    ]);
    assert_violations!(&db, SummariseRow { id: vec![1; 16], focus: Some("f".to_owned()) }, [
        "empty focus" => |row| row.focus = Some(String::new()),
        "focus too long" => |row| row.focus = Some("x".repeat(2049)),
    ]);
    assert_violations!(&db, CarryOutRow {
        id: vec![1; 16],
        plan: vec![2; 16],
        leaf: vec![3; 16],
        start: "continue".to_owned(),
        note: Some("n".to_owned()),
    }, [
        "start" => |row| row.start = "later".to_owned(),
        "empty note" => |row| row.note = Some(String::new()),
        "note too long" => |row| row.note = Some("x".repeat(24_577)),
    ]);
}

#[tokio::test]
async fn message_payload_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, TurnPayloadRow {
        id: vec![1; 16],
        inline: Some("hello".to_owned()),
        blob: None,
        preview: None,
        len: 5,
    }, [
        "inline too long" => |row| row.inline = Some("x".repeat(24_577)),
        "inline and blob both set" => |row| { row.blob = Some(vec![2; 32]); row.preview = Some("h".to_owned()); },
        "neither" => |row| row.inline = None,
        "preview without blob" => |row| row.preview = Some("h".to_owned()),
        "preview too long" => |row| { row.inline = None; row.blob = Some(vec![2; 32]); row.preview = Some("x".repeat(2049)); },
        "length too large" => |row| row.len = 67_108_865,
        "negative length" => |row| row.len = -1,
    ]);
    assert_violations!(&db, EditRow {
        id: vec![1; 16],
        turn: vec![2; 16],
        inline: Some("hello".to_owned()),
        blob: None,
        preview: None,
        len: 5,
    }, [
        "inline too long" => |row| row.inline = Some("x".repeat(24_577)),
        "inline and blob both set" => |row| { row.blob = Some(vec![2; 32]); row.preview = Some("h".to_owned()); },
        "neither" => |row| row.inline = None,
        "blob without preview" => |row| { row.inline = None; row.blob = Some(vec![2; 32]); },
        "length too large" => |row| row.len = 67_108_865,
    ]);
    assert_violations!(&db, PayloadAttachmentRow {
        id: vec![1; 16],
        ordinal: 0,
        digest: vec![2; 32],
        name: "a".to_owned(),
    }, [
        "ordinal too large" => |row| row.ordinal = 16,
        "empty name" => |row| row.name = String::new(),
        "long name" => |row| row.name = "x".repeat(256),
    ]);
}

#[tokio::test]
async fn set_policy_payload_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, PolicyRow {
        id: vec![1; 16],
        mode: None,
        profile: "keep".to_owned(),
        profile_id: None,
        timeout: "keep".to_owned(),
        timeout_ms: None,
    }, [
        "mode" => |row| row.mode = Some("yolo".to_owned()),
        "profile choice" => |row| row.profile = "maybe".to_owned(),
        "set without a profile" => |row| row.profile = "set".to_owned(),
        "profile without set" => |row| row.profile_id = Some(vec![2; 16]),
        "profile length" => |row| { row.profile = "set".to_owned(); row.profile_id = Some(vec![2; 15]); },
        "timeout choice" => |row| row.timeout = "maybe".to_owned(),
        "set without a timeout" => |row| row.timeout = "set".to_owned(),
        "timeout without set" => |row| row.timeout_ms = Some(30_000),
        "timeout out of range" => |row| { row.timeout = "set".to_owned(); row.timeout_ms = Some(1); },
    ]);
    let add = PolicyRuleRow {
        id: vec![1; 16],
        ordinal: 0,
        op: "add".to_owned(),
        tool: Some("edit".to_owned()),
        effect: Some("network".to_owned()),
        matcher: Some("any".to_owned()),
        pattern: Some(String::new()),
        rule: None,
    };
    assert_violations!(&db, add, [
        "ordinal too large" => |row| row.ordinal = 32,
        "op" => |row| row.op = "toggle".to_owned(),
        "add without a tool" => |row| row.tool = None,
        "add without an effect" => |row| row.effect = None,
        "add without a matcher" => |row| row.matcher = None,
        "add without a pattern" => |row| row.pattern = None,
        "add with a rule id" => |row| row.rule = Some(vec![2; 16]),
        "empty tool" => |row| row.tool = Some(String::new()),
        "bad effect" => |row| row.effect = Some("fly".to_owned()),
        "bad matcher" => |row| row.matcher = Some("regex".to_owned()),
        "any with a pattern" => |row| row.pattern = Some("x".to_owned()),
        "glob without a pattern" => |row| row.matcher = Some("path_glob".to_owned()),
        "long pattern" => |row| { row.matcher = Some("path_glob".to_owned()); row.pattern = Some("x".repeat(513)); },
    ]);
    let remove = PolicyRuleRow {
        id: vec![1; 16],
        ordinal: 0,
        op: "remove".to_owned(),
        tool: None,
        effect: None,
        matcher: None,
        pattern: None,
        rule: Some(vec![2; 16]),
    };
    assert_violations!(&db, remove, [
        "remove without a rule id" => |row| row.rule = None,
        "rule id length" => |row| row.rule = Some(vec![2; 15]),
        "remove with a tool" => |row| row.tool = Some("edit".to_owned()),
        "remove with an effect" => |row| row.effect = Some("network".to_owned()),
        "remove with a matcher" => |row| row.matcher = Some("any".to_owned()),
        "remove with a pattern" => |row| row.pattern = Some(String::new()),
    ]);
}

#[tokio::test]
async fn other_payload_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, ExecuteRow {
        id: vec![1; 16],
        argv: vec![1, 1, b'x'],
        cwd: String::new(),
        timeout: 1000,
    }, [
        "argv too short" => |row| row.argv = vec![0],
        "argv too long" => |row| row.argv = vec![0; 16_385],
        "cwd too long" => |row| row.cwd = "x".repeat(1025),
        "timeout too small" => |row| row.timeout = 999,
        "timeout too large" => |row| row.timeout = 1_800_001,
    ]);
    assert_violations!(&db, TitleRow { id: vec![1; 16], title: "t".to_owned() }, [
        "long title" => |row| row.title = "x".repeat(201),
    ]);
    assert_violations!(&db, StopRow { id: vec![1; 16], scope: "everything".to_owned(), target: None }, [
        "scope" => |row| row.scope = "some".to_owned(),
        "item without a target" => |row| row.scope = "item".to_owned(),
        "target without item" => |row| row.target = Some(vec![2; 16]),
    ]);
    assert_violations!(&db, StopTargetRow {
        stop: vec![1; 16],
        target: vec![2; 16],
        prior: "running".to_owned(),
        result: "stopping".to_owned(),
    }, [
        "prior" => |row| row.prior = "paused".to_owned(),
        "result" => |row| row.result = "paused".to_owned(),
    ]);
    assert_violations!(&db, ResourceRow {
        id: vec![1; 16],
        resource: "folder".to_owned(),
        key: String::new(),
        mode: "shared".to_owned(),
    }, [
        "resource" => |row| row.resource = "gpu".to_owned(),
        "key too long" => |row| row.key = "x".repeat(65),
        "mode" => |row| row.mode = "lent".to_owned(),
    ]);
}

#[tokio::test]
async fn feed_attempt_and_idempotency_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, ChangeRow {
        seq: 1,
        id: vec![1; 16],
        change: "enqueued".to_owned(),
        revision: 1,
        kind: "master".to_owned(),
        device: None,
        at: 0,
    }, [
        "change" => |row| row.change = "poked".to_owned(),
        "revision zero" => |row| row.revision = 0,
        "actor" => |row| row.kind = "robot".to_owned(),
        "device without id" => |row| row.kind = "device".to_owned(),
        "negative time" => |row| row.at = -1,
    ]);
    assert_violations!(&db, AttemptRow {
        id: vec![1; 16],
        item: vec![2; 16],
        call: Some(vec![3; 16]),
        action: "tool".to_owned(),
        state: "started".to_owned(),
        started: 0,
        finished: None,
    }, [
        "id length" => |row| row.id = vec![1; 15],
        "action" => |row| row.action = "other".to_owned(),
        "tool without a call" => |row| row.call = None,
        "call without tool" => |row| row.action = "workspace_action".to_owned(),
        "state" => |row| row.state = "paused".to_owned(),
        "finished without a time" => |row| row.state = "finished".to_owned(),
        "started with a time" => |row| row.finished = Some(1),
        "negative start" => |row| row.started = -1,
    ]);
    assert_violations!(&db, IdempotencyRow {
        actor: vec![1; 32],
        key: vec![2; 16],
        kind: "enqueue".to_owned(),
        digest: vec![3; 32],
        result: Vec::new(),
        created: 0,
    }, [
        "actor length" => |row| row.actor = vec![1; 16],
        "key length" => |row| row.key = vec![1; 32],
        "kind too long" => |row| row.kind = "x".repeat(49),
        "digest length" => |row| row.digest = vec![1; 16],
        "result too long" => |row| row.result = vec![0; 4097],
        "negative time" => |row| row.created = -1,
    ]);
}

#[tokio::test]
async fn blob_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, BlobRow {
        digest: vec![1; 32],
        size: 0,
        created: 0,
    }, [
        "digest length" => |row| row.digest = vec![1; 16],
        "negative size" => |row| row.size = -1,
        "size too large" => |row| row.size = 67_108_865,
        "negative time" => |row| row.created = -1,
    ]);
    assert_violations!(&db, BlobRefRow { digest: vec![1; 32], event: Some(1), item: None }, [
        "no holder" => |row| row.event = None,
        "two holders" => |row| row.item = Some(vec![2; 16]),
    ]);
}
