//! Reads and validates stored call rows.
use crate::prelude::*;

use event_records::{EffectSet, ToolOrigin};
use id_base::{ToolCallId, TurnId};
use session::{ToolCallRecord, ToolDecision};
use work_queue::Effects;

use crate::{
    columns::{
        JoinedBlob, args_from, blob, bounded, bytes_from, diff_from, flag_from, int_from,
        optional_bounded, optional_bytes_from, optional_int_from, optional_seq_from, seq_from,
        text_from, tool_status_from,
    },
    error::corrupt,
};

const ENTITY: SessionEntity = SessionEntity::ToolCall;

struct ToolRow {
    tool_call_id: Vec<u8>,
    turn_id: Vec<u8>,
    round: i64,
    ordinal: i64,
    origin: String,
    parent_tool_call_id: Option<Vec<u8>>,
    line_hint: Option<i64>,
    provider_call_id: Option<String>,
    tool_name: String,
    effects: i64,
    subject: Vec<u8>,
    args_digest: Vec<u8>,
    args_size: i64,
    environment: Option<Vec<u8>>,
    deadline_class: Option<Vec<u8>>,
    deadline_ms: Option<i64>,
    capture: Option<Vec<u8>>,
    result: Option<Vec<u8>>,
    result_blob: Option<Vec<u8>>,
    args_inline: Option<String>,
    args_blob: Option<Vec<u8>>,
    args_preview: Option<String>,
    decision: String,
    matched_rule: Option<Vec<u8>>,
    state: String,
    status: Option<String>,
    exit_code: Option<i64>,
    summary: Option<String>,
    output_blob: Option<Vec<u8>>,
    output_preview: Option<String>,
    output_truncated: i64,
    diff_blob: Option<Vec<u8>>,
    diff_files: Option<i64>,
    diff_insertions: Option<i64>,
    diff_deletions: Option<i64>,
    duration_ms: Option<i64>,
    partial_effects: String,
    child_digest: Option<Vec<u8>>,
    store_manifest: Option<Vec<u8>>,
    manifest_size: Option<i64>,
    manifest_media_type: Option<String>,
    requested_seq: i64,
    started_seq: Option<i64>,
    completed_seq: Option<i64>,
    args_blob_size: Option<i64>,
    args_media_type: Option<String>,
    output_size: Option<i64>,
    output_media_type: Option<String>,
    diff_size: Option<i64>,
    diff_media_type: Option<String>,
}

fn decision_from(decision: &str, rule: Option<&[u8]>) -> StoreResult<ToolDecision> {
    match (decision, rule) {
        ("auto_allowed", None) => Ok(ToolDecision::AutoAllowed),
        ("rule_allowed", Some(rule)) => Ok(ToolDecision::RuleAllowed(bytes_from(
            rule,
            ENTITY,
            "matched_rule",
        )?)),
        ("needs_approval", None) => Ok(ToolDecision::NeedsApproval),
        ("not_permitted", None) => Ok(ToolDecision::NotPermitted),
        ("delegated", None) => Ok(ToolDecision::Delegated),
        _ => Err(corrupt(ENTITY, "decision")),
    }
}

impl TryFrom<ToolRow> for ToolCallRecord {
    type Error = session::Error;

    fn try_from(row: ToolRow) -> StoreResult<Self> {
        let args = JoinedBlob {
            digest: row.args_blob,
            size: row.args_blob_size,
            media_type: row.args_media_type,
        };
        let output = JoinedBlob {
            digest: row.output_blob,
            size: row.output_size,
            media_type: row.output_media_type,
        };
        let diff = JoinedBlob {
            digest: row.diff_blob,
            size: row.diff_size,
            media_type: row.diff_media_type,
        };
        let record = Self {
            tool_call_id: bytes_from(&row.tool_call_id, ENTITY, "tool_call_id")?,
            turn_id: bytes_from(&row.turn_id, ENTITY, "turn_id")?,
            round: int_from(row.round, ENTITY, "round")?,
            origin: match row.origin.as_str() {
                "model" => ToolOrigin::Model {
                    provider_call_id: bounded(
                        row.provider_call_id
                            .ok_or_else(|| corrupt(ENTITY, "provider_call_id"))?,
                        ENTITY,
                        "provider_call_id",
                    )?,
                    ordinal: int_from(row.ordinal, ENTITY, "ordinal")?,
                },
                "script" => ToolOrigin::Script {
                    parent: bytes_from(
                        row.parent_tool_call_id
                            .as_deref()
                            .ok_or_else(|| corrupt(ENTITY, "parent_tool_call_id"))?,
                        ENTITY,
                        "parent_tool_call_id",
                    )?,
                    ordinal: int_from(row.ordinal, ENTITY, "ordinal")?,
                    line_hint: row
                        .line_hint
                        .map(|value| int_from(value, ENTITY, "line_hint"))
                        .transpose()?,
                },
                _ => return Err(corrupt(ENTITY, "origin")),
            },
            tool_name: bounded(row.tool_name, ENTITY, "tool_name")?,
            effects: EffectSet::from_bits(int_from(row.effects, ENTITY, "effects")?),
            subject: serde_base::decode_strict(&row.subject).stored(ENTITY, "subject")?,
            args_digest: bytes_from(&row.args_digest, ENTITY, "args_digest")?,
            args_size: int_from(row.args_size, ENTITY, "args_size")?,
            environment: optional_bytes_from(row.environment.as_deref(), ENTITY, "environment")?,
            deadline_class: row
                .deadline_class
                .as_deref()
                .map(serde_base::decode_strict)
                .transpose()
                .stored(ENTITY, "deadline_class")?,
            deadline_ms: optional_int_from(row.deadline_ms, ENTITY, "deadline_ms")?,
            capture: row
                .capture
                .as_deref()
                .map(serde_base::decode_strict)
                .transpose()
                .stored(ENTITY, "capture")?,
            result: super::result::read(row.result.as_deref(), row.result_blob.as_deref())?,
            args: args_from(row.args_inline, args, row.args_preview)?,
            decision: decision_from(&row.decision, row.matched_rule.as_deref())?,
            state: text_from(&row.state, ENTITY, "state")?,
            status: row.status.as_deref().map(tool_status_from).transpose()?,
            exit_code: optional_int_from(row.exit_code, ENTITY, "exit_code")?,
            summary: optional_bounded(row.summary, ENTITY, "summary")?,
            output: output.into_ref(ENTITY, "output_blob")?,
            output_preview: optional_bounded(row.output_preview, ENTITY, "output_preview")?,
            output_truncated: flag_from(row.output_truncated, ENTITY, "output_truncated")?,
            diff: diff_from(
                diff,
                row.diff_files,
                row.diff_insertions,
                row.diff_deletions,
                ENTITY,
            )?,
            duration_ms: optional_int_from(row.duration_ms, ENTITY, "duration_ms")?,
            partial_effects: text_from::<Effects>(&row.partial_effects, ENTITY, "partial_effects")?,
            child_digest: row
                .child_digest
                .as_deref()
                .map(serde_base::decode_strict)
                .transpose()
                .stored(ENTITY, "child_digest")?,
            store_manifest: JoinedBlob {
                digest: row.store_manifest,
                size: row.manifest_size,
                media_type: row.manifest_media_type,
            }
            .into_ref(ENTITY, "store_manifest")?,
            requested_seq: seq_from(row.requested_seq, ENTITY, "requested_seq")?,
            started_seq: optional_seq_from(row.started_seq, ENTITY, "started_seq")?,
            completed_seq: optional_seq_from(row.completed_seq, ENTITY, "completed_seq")?,
        };
        let (digest, size) = match &record.args {
            event_records::ArgsContent::Inline(text) => (
                integrity_base::BlobDigest::of(text.as_str().as_bytes()),
                text.len() as u64,
            ),
            event_records::ArgsContent::Blob { blob, .. } => (blob.digest, blob.size),
        };
        if (record.args_digest, record.args_size) != (digest, size) {
            return Err(corrupt(ENTITY, "args_identity"));
        }
        Ok(record)
    }
}

/// Reads a turn's tool calls by round and ordinal.
pub(crate) async fn read_tool_calls(
    conn: &mut SqliteConnection,
    turn: TurnId,
) -> StoreResult<Vec<ToolCallRecord>> {
    let id = blob(&turn);
    let rows = sqlx::query_as!(
        ToolRow,
        r#"SELECT t.tool_call_id, t.turn_id, t.round, t.ordinal, t.origin, t.parent_tool_call_id, t.line_hint, t.provider_call_id, t.tool_name,
                  t.effects, t.subject, t.args_digest, t.args_size, t.environment, t.deadline_class, t.deadline_ms, t.capture, t.result, t.result_blob, t.args_inline, t.args_blob, t.args_preview, t.decision, t.matched_rule,
                  t.state, t.status, t.exit_code, t.summary, t.output_blob, t.output_preview,
                  t.output_truncated, t.diff_blob, t.diff_files, t.diff_insertions, t.diff_deletions,
                  t.duration_ms, t.partial_effects, t.child_digest, t.store_manifest, t.requested_seq, t.started_seq, t.completed_seq,
                  a.size AS "args_blob_size?", t.args_media_type AS "args_media_type?",
                  o.size AS "output_size?", t.output_media_type AS "output_media_type?",
                  d.size AS "diff_size?", t.diff_media_type AS "diff_media_type?",
                  m.size AS "manifest_size?", t.manifest_media_type AS "manifest_media_type?"
           FROM tool_calls t
           LEFT JOIN blobs a ON a.digest = t.args_blob
           LEFT JOIN blobs o ON o.digest = t.output_blob
           LEFT JOIN blobs d ON d.digest = t.diff_blob
           LEFT JOIN blobs m ON m.digest = t.store_manifest
           WHERE t.turn_id = ?1 AND t.origin = 'model' ORDER BY t.round, t.ordinal"#,
        id,
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    rows.into_iter().map(ToolCallRecord::try_from).collect()
}

/// Reads call history needed by the running-turn fold.
pub(crate) async fn read_running_tool_calls(
    conn: &mut SqliteConnection,
    turn: TurnId,
) -> StoreResult<Vec<ToolCallRecord>> {
    let id = blob(&turn);
    let rows = sqlx::query_as!(
        ToolRow,
        r#"SELECT t.tool_call_id, t.turn_id, t.round, t.ordinal, t.origin, t.parent_tool_call_id, t.line_hint, t.provider_call_id, t.tool_name,
                  t.effects, t.subject, t.args_digest, t.args_size, t.environment, t.deadline_class, t.deadline_ms, t.capture, t.result, t.result_blob, t.args_inline, t.args_blob, t.args_preview, t.decision, t.matched_rule,
                  t.state, t.status, t.exit_code, t.summary, t.output_blob, t.output_preview,
                  t.output_truncated, t.diff_blob, t.diff_files, t.diff_insertions, t.diff_deletions,
                  t.duration_ms, t.partial_effects, t.child_digest, t.store_manifest, t.requested_seq, t.started_seq, t.completed_seq,
                  a.size AS "args_blob_size?", t.args_media_type AS "args_media_type?",
                  o.size AS "output_size?", t.output_media_type AS "output_media_type?",
                  d.size AS "diff_size?", t.diff_media_type AS "diff_media_type?",
                  m.size AS "manifest_size?", t.manifest_media_type AS "manifest_media_type?"
           FROM tool_calls t
           LEFT JOIN blobs a ON a.digest = t.args_blob
           LEFT JOIN blobs o ON o.digest = t.output_blob
           LEFT JOIN blobs d ON d.digest = t.diff_blob
           LEFT JOIN blobs m ON m.digest = t.store_manifest
           WHERE t.turn_id = ?1 AND t.state <> 'completed' ORDER BY t.round, t.ordinal"#,
        id,
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    rows.into_iter().map(ToolCallRecord::try_from).collect()
}

pub(super) async fn next_child(
    conn: &mut SqliteConnection,
    parent: &[u8],
    next: i64,
    high: i64,
) -> StoreResult<Option<ToolCallRecord>> {
    let row = sqlx::query_as!(
        ToolRow,
        r#"SELECT t.tool_call_id, t.turn_id, t.round, t.ordinal, t.origin, t.parent_tool_call_id, t.line_hint, t.provider_call_id, t.tool_name,
                  t.effects, t.subject, t.args_digest, t.args_size, t.environment, t.deadline_class, t.deadline_ms, t.capture, t.result, t.result_blob, t.args_inline, t.args_blob, t.args_preview, t.decision, t.matched_rule,
                  t.state, t.status, t.exit_code, t.summary, t.output_blob, t.output_preview,
                  t.output_truncated, t.diff_blob, t.diff_files, t.diff_insertions, t.diff_deletions,
                  t.duration_ms, t.partial_effects, t.child_digest, t.store_manifest, t.requested_seq, t.started_seq, t.completed_seq,
                  a.size AS "args_blob_size?", t.args_media_type AS "args_media_type?",
                  o.size AS "output_size?", t.output_media_type AS "output_media_type?",
                  d.size AS "diff_size?", t.diff_media_type AS "diff_media_type?",
                  m.size AS "manifest_size?", t.manifest_media_type AS "manifest_media_type?"
           FROM tool_calls t
           LEFT JOIN blobs a ON a.digest = t.args_blob
           LEFT JOIN blobs o ON o.digest = t.output_blob
           LEFT JOIN blobs d ON d.digest = t.diff_blob
           LEFT JOIN blobs m ON m.digest = t.store_manifest
           WHERE t.parent_tool_call_id = ?1 AND t.origin = 'script' AND t.ordinal >= ?2 AND t.ordinal < ?3 ORDER BY t.ordinal LIMIT 1"#,
        parent, next, high,
    ).fetch_optional(&mut *conn).await.sql(ENTITY)?;
    row.map(ToolCallRecord::try_from).transpose()
}

/// The next child without a completion, through the index of a turn's active calls.
pub(super) async fn next_open_child(
    conn: &mut SqliteConnection,
    turn: &[u8],
    parent: &[u8],
    next: i64,
) -> StoreResult<Option<ToolCallRecord>> {
    let row = sqlx::query_as!(
        ToolRow,
        r#"SELECT t.tool_call_id, t.turn_id, t.round, t.ordinal, t.origin, t.parent_tool_call_id, t.line_hint, t.provider_call_id, t.tool_name,
                  t.effects, t.subject, t.args_digest, t.args_size, t.environment, t.deadline_class, t.deadline_ms, t.capture, t.result, t.result_blob, t.args_inline, t.args_blob, t.args_preview, t.decision, t.matched_rule,
                  t.state, t.status, t.exit_code, t.summary, t.output_blob, t.output_preview,
                  t.output_truncated, t.diff_blob, t.diff_files, t.diff_insertions, t.diff_deletions,
                  t.duration_ms, t.partial_effects, t.child_digest, t.store_manifest, t.requested_seq, t.started_seq, t.completed_seq,
                  a.size AS "args_blob_size?", t.args_media_type AS "args_media_type?",
                  o.size AS "output_size?", t.output_media_type AS "output_media_type?",
                  d.size AS "diff_size?", t.diff_media_type AS "diff_media_type?",
                  m.size AS "manifest_size?", t.manifest_media_type AS "manifest_media_type?"
           FROM tool_calls t
           LEFT JOIN blobs a ON a.digest = t.args_blob
           LEFT JOIN blobs o ON o.digest = t.output_blob
           LEFT JOIN blobs d ON d.digest = t.diff_blob
           LEFT JOIN blobs m ON m.digest = t.store_manifest
           WHERE t.turn_id = ?1 AND t.parent_tool_call_id = ?2 AND t.state <> 'completed' AND t.ordinal >= ?3 ORDER BY t.ordinal LIMIT 1"#,
        turn, parent, next,
    ).fetch_optional(&mut *conn).await.sql(ENTITY)?;
    row.map(ToolCallRecord::try_from).transpose()
}

pub(super) async fn next_script(
    conn: &mut SqliteConnection,
    turn: &[u8],
    after: i64,
    high: i64,
) -> StoreResult<Option<ToolCallRecord>> {
    let row = sqlx::query_as!(
        ToolRow,
        r#"SELECT t.tool_call_id, t.turn_id, t.round, t.ordinal, t.origin, t.parent_tool_call_id, t.line_hint, t.provider_call_id, t.tool_name,
                  t.effects, t.subject, t.args_digest, t.args_size, t.environment, t.deadline_class, t.deadline_ms, t.capture, t.result, t.result_blob, t.args_inline, t.args_blob, t.args_preview, t.decision, t.matched_rule,
                  t.state, t.status, t.exit_code, t.summary, t.output_blob, t.output_preview,
                  t.output_truncated, t.diff_blob, t.diff_files, t.diff_insertions, t.diff_deletions,
                  t.duration_ms, t.partial_effects, t.child_digest, t.store_manifest, t.requested_seq, t.started_seq, t.completed_seq,
                  a.size AS "args_blob_size?", t.args_media_type AS "args_media_type?",
                  o.size AS "output_size?", t.output_media_type AS "output_media_type?",
                  d.size AS "diff_size?", t.diff_media_type AS "diff_media_type?",
                  m.size AS "manifest_size?", t.manifest_media_type AS "manifest_media_type?"
           FROM tool_calls t
           LEFT JOIN blobs a ON a.digest = t.args_blob
           LEFT JOIN blobs o ON o.digest = t.output_blob
           LEFT JOIN blobs d ON d.digest = t.diff_blob
           LEFT JOIN blobs m ON m.digest = t.store_manifest
           WHERE t.turn_id = ?1 AND t.origin = 'model' AND t.tool_name = 'run_script' AND t.requested_seq > ?2 AND t.requested_seq <= ?3 ORDER BY t.requested_seq LIMIT 1"#,
        turn, after, high,
    ).fetch_optional(&mut *conn).await.sql(ENTITY)?;
    row.map(ToolCallRecord::try_from).transpose()
}

/// Reads a single call by its durable identity.
pub(crate) async fn select_tool_call(
    conn: &mut SqliteConnection,
    call: ToolCallId,
) -> StoreResult<Option<ToolCallRecord>> {
    let id = blob(&call);
    let row = sqlx::query_as!(ToolRow,
        r#"SELECT t.tool_call_id, t.turn_id, t.round, t.ordinal, t.origin, t.parent_tool_call_id, t.line_hint, t.provider_call_id, t.tool_name,
                  t.effects, t.subject, t.args_digest, t.args_size, t.environment, t.deadline_class, t.deadline_ms, t.capture, t.result, t.result_blob, t.args_inline, t.args_blob, t.args_preview, t.decision, t.matched_rule,
                  t.state, t.status, t.exit_code, t.summary, t.output_blob, t.output_preview,
                  t.output_truncated, t.diff_blob, t.diff_files, t.diff_insertions, t.diff_deletions,
                  t.duration_ms, t.partial_effects, t.child_digest, t.store_manifest, t.requested_seq, t.started_seq, t.completed_seq,
                  a.size AS "args_blob_size?", t.args_media_type AS "args_media_type?",
                  o.size AS "output_size?", t.output_media_type AS "output_media_type?",
                  d.size AS "diff_size?", t.diff_media_type AS "diff_media_type?",
                  m.size AS "manifest_size?", t.manifest_media_type AS "manifest_media_type?"
           FROM tool_calls t
           LEFT JOIN blobs a ON a.digest = t.args_blob
           LEFT JOIN blobs o ON o.digest = t.output_blob
           LEFT JOIN blobs d ON d.digest = t.diff_blob
           LEFT JOIN blobs m ON m.digest = t.store_manifest
           WHERE t.tool_call_id = ?1"#,
        id,
    ).fetch_optional(&mut *conn).await.sql(ENTITY)?;
    row.map(ToolCallRecord::try_from).transpose()
}
