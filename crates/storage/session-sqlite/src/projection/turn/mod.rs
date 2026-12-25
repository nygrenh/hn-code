//! `turns`.
use crate::prelude::*;

use event_records::{SeenFilesUpdate, Usage};
use id_base::TurnId;
use session::{AutoHold, ContextStart, ParentTurn, SeenFilesRecord, TurnEnded, TurnRecord};
use work_queue::{Effects, FailureClass};

use crate::columns::{
    JoinedBlob, UsageColumns, blob, bounded, bytes_from, flag_from, int_from, optional_blob,
    optional_bytes_from, optional_int, optional_int_from, optional_seq, optional_seq_from,
    optional_text_from, optional_time_from, seq, seq_from, text_from, time_from,
};

use crate::error::{corrupt, not_found};

use super::one_row;

const ENTITY: SessionEntity = SessionEntity::Turn;

struct TurnRow {
    turn_id: Vec<u8>,
    item_id: Vec<u8>,
    parent_turn_id: Option<Vec<u8>>,
    supersedes_turn_id: Option<Vec<u8>>,
    origin: String,
    depth: i64,
    state: String,
    profile_id: Option<Vec<u8>>,
    provider_kind: String,
    model: String,
    mode: String,
    entry_root_id: Option<Vec<u8>>,
    entry_hold: i64,
    exit_root_id: Option<Vec<u8>>,
    exit_hold: i64,
    plan_id: Option<Vec<u8>>,
    failure_class: Option<String>,
    ending_effects: Option<String>,
    rounds: i64,
    answered: bool,
    usage_input: i64,
    usage_output: i64,
    usage_reasoning: i64,
    usage_cache_read: i64,
    usage_cache_write: i64,
    usage_cost: Option<i64>,
    usage_upstream_cost: Option<i64>,
    store_manifest: Option<Vec<u8>>,
    manifest_size: Option<i64>,
    manifest_media_type: Option<String>,
    seen_files: Option<Vec<u8>>,
    seen_size: Option<i64>,
    seen_media_type: Option<String>,
    seen_lost: i64,
    active_ms: Option<i64>,
    started_seq: i64,
    finished_seq: Option<i64>,
    started_at: i64,
    finished_at: Option<i64>,
}

fn start_from(root: Option<&[u8]>, hold: i64, detail: &'static str) -> StoreResult<ContextStart> {
    Ok(ContextStart {
        root: optional_bytes_from(root, ENTITY, detail)?,
        hold: match hold {
            0 => AutoHold::None,
            1 => AutoHold::UntilFull,
            _ => return Err(corrupt(ENTITY, detail)),
        },
    })
}

const fn hold_column(hold: AutoHold) -> i64 {
    match hold {
        AutoHold::None => 0,
        AutoHold::UntilFull => 1,
    }
}

impl TryFrom<TurnRow> for TurnRecord {
    type Error = session::Error;

    fn try_from(row: TurnRow) -> StoreResult<Self> {
        let usage = UsageColumns {
            input: row.usage_input,
            output: row.usage_output,
            reasoning: row.usage_reasoning,
            cache_read: row.usage_cache_read,
            cache_write: row.usage_cache_write,
            cost: row.usage_cost,
            upstream_cost: row.usage_upstream_cost,
        };
        Ok(Self {
            turn_id: bytes_from(&row.turn_id, ENTITY, "turn_id")?,
            item_id: bytes_from(&row.item_id, ENTITY, "item_id")?,
            parent_turn_id: optional_bytes_from(row.parent_turn_id.as_deref(), ENTITY, "parent")?,
            supersedes_turn_id: optional_bytes_from(
                row.supersedes_turn_id.as_deref(),
                ENTITY,
                "supersedes",
            )?,
            origin: text_from(&row.origin, ENTITY, "origin")?,
            depth: int_from(row.depth, ENTITY, "depth")?,
            state: text_from(&row.state, ENTITY, "state")?,
            profile_id: optional_bytes_from(row.profile_id.as_deref(), ENTITY, "profile_id")?,
            provider_kind: bounded(row.provider_kind, ENTITY, "provider_kind")?,
            model: bounded(row.model, ENTITY, "model")?,
            mode: text_from(&row.mode, ENTITY, "mode")?,
            entry: start_from(row.entry_root_id.as_deref(), row.entry_hold, "entry")?,
            exit: start_from(row.exit_root_id.as_deref(), row.exit_hold, "exit")?,
            plan_id: optional_bytes_from(row.plan_id.as_deref(), ENTITY, "plan_id")?,
            failure_class: optional_text_from::<FailureClass>(
                row.failure_class.as_deref(),
                ENTITY,
                "failure_class",
            )?,
            ending_effects: optional_text_from::<Effects>(
                row.ending_effects.as_deref(),
                ENTITY,
                "ending_effects",
            )?,
            rounds: int_from(row.rounds, ENTITY, "rounds")?,
            answered: row.answered,
            usage: usage.into_usage(ENTITY)?,
            store_manifest: JoinedBlob {
                digest: row.store_manifest,
                size: row.manifest_size,
                media_type: row.manifest_media_type,
            }
            .into_ref(ENTITY, "store_manifest")?,
            seen_files: SeenFilesRecord {
                blob: JoinedBlob {
                    digest: row.seen_files,
                    size: row.seen_size,
                    media_type: row.seen_media_type,
                }
                .into_ref(ENTITY, "seen_files")?,
                lost: flag_from(row.seen_lost, ENTITY, "seen_lost")?,
            },
            active_ms: optional_int_from(row.active_ms, ENTITY, "active_ms")?,
            started_seq: seq_from(row.started_seq, ENTITY, "started_seq")?,
            finished_seq: optional_seq_from(row.finished_seq, ENTITY, "finished_seq")?,
            started_at: time_from(row.started_at, ENTITY, "started_at")?,
            finished_at: optional_time_from(row.finished_at, ENTITY, "finished_at")?,
        })
    }
}

pub(super) async fn insert(conn: &mut SqliteConnection, turn: &TurnRecord) -> StoreResult<()> {
    let id = blob(&turn.turn_id);
    let item = blob(&turn.item_id);
    let parent = optional_blob(turn.parent_turn_id.as_ref());
    let supersedes = optional_blob(turn.supersedes_turn_id.as_ref());
    let origin = turn.origin.as_str();
    let depth = i64::from(turn.depth);
    let state = turn.state.as_str();
    let profile = optional_blob(turn.profile_id.as_ref());
    let provider = turn.provider_kind.as_str();
    let model = turn.model.as_str();
    let mode = turn.mode.as_str();
    let entry_root = optional_blob(turn.entry.root.as_ref());
    let entry_hold = hold_column(turn.entry.hold);
    let exit_root = optional_blob(turn.exit.root.as_ref());
    let exit_hold = hold_column(turn.exit.hold);
    let plan = optional_blob(turn.plan_id.as_ref());
    let class = turn.failure_class.map(FailureClass::as_str);
    let effects = turn.ending_effects.map(Effects::as_str);
    let rounds = i64::from(turn.rounds);
    let usage = UsageColumns::try_from(turn.usage)?;
    let active = optional_int(turn.active_ms, "active_ms")?;
    let started = seq(turn.started_seq)?;
    let finished = optional_seq(turn.finished_seq)?;
    let started_at = turn.started_at.unix_millis();
    let finished_at = turn.finished_at.map(Timestamp::unix_millis);
    sqlx::query!(
        "INSERT INTO turns
           (turn_id, item_id, parent_turn_id, supersedes_turn_id, origin, depth, state, profile_id,
            provider_kind, model, mode, failure_class, ending_effects, rounds, usage_input,
            usage_output, usage_reasoning, usage_cache_read, usage_cache_write, usage_cost,
            usage_upstream_cost, active_ms, started_seq, finished_seq, started_at, finished_at, entry_root_id,
            entry_hold, exit_root_id, exit_hold, plan_id, store_manifest, manifest_media_type,
            seen_files, seen_media_type, seen_lost)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
                 ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31,
                 (SELECT store_manifest FROM turns WHERE turn_id = ?3), (SELECT manifest_media_type FROM turns WHERE turn_id = ?3),
                 (SELECT seen_files FROM turns WHERE turn_id = ?3), (SELECT seen_media_type FROM turns WHERE turn_id = ?3),
                 COALESCE((SELECT seen_lost FROM turns WHERE turn_id = ?3), 0))",
        id,
        item,
        parent,
        supersedes,
        origin,
        depth,
        state,
        profile,
        provider,
        model,
        mode,
        class,
        effects,
        rounds,
        usage.input,
        usage.output,
        usage.reasoning,
        usage.cache_read,
        usage.cache_write,
        usage.cost,
        usage.upstream_cost,
        active,
        started,
        finished,
        started_at,
        finished_at,
        entry_root,
        entry_hold,
        exit_root,
        exit_hold,
        plan,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    super::progress::write(conn, turn.turn_id, &session::RunningToolProgress::default()).await?;
    Ok(())
}

pub(super) async fn set_usage(
    conn: &mut SqliteConnection,
    turn: TurnId,
    rounds: u32,
    usage: Usage,
) -> StoreResult<()> {
    let id = blob(&turn);
    let rounds = i64::from(rounds);
    let usage = UsageColumns::try_from(usage)?;
    let changed = sqlx::query!(
        "UPDATE turns SET rounds = ?1, usage_input = ?2, usage_output = ?3, usage_reasoning = ?4,
           usage_cache_read = ?5, usage_cache_write = ?6, usage_cost = ?7,
           usage_upstream_cost = ?8
         WHERE turn_id = ?9",
        rounds,
        usage.input,
        usage.output,
        usage.reasoning,
        usage.cache_read,
        usage.cache_write,
        usage.cost,
        usage.upstream_cost,
        id,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    one_row(changed, ENTITY, "unknown turn")
}

/// Applies what a script of the running `turn` did to the files its branch has seen.
pub(super) async fn update_seen_files(
    conn: &mut SqliteConnection,
    turn: TurnId,
    update: &SeenFilesUpdate,
) -> StoreResult<()> {
    let id = blob(&turn);
    let changed = match update {
        SeenFilesUpdate::Unchanged => return Ok(()),
        SeenFilesUpdate::Stored(stored) => {
            let digest = blob(&stored.digest);
            let media_type = stored.media_type.as_str();
            sqlx::query!(
                "UPDATE turns SET seen_files = ?1, seen_media_type = ?2, seen_lost = 0
                 WHERE turn_id = ?3 AND state = 'running'",
                digest,
                media_type,
                id,
            )
            .execute(&mut *conn)
            .await
        }
        SeenFilesUpdate::Lost => {
            sqlx::query!(
                "UPDATE turns SET seen_lost = 1 WHERE turn_id = ?1 AND state = 'running'",
                id,
            )
            .execute(&mut *conn)
            .await
        }
    };
    let changed = changed.sql(ENTITY)?.rows_affected();
    one_row(changed, ENTITY, "turn is not running")
}

pub(super) async fn set_starts(
    conn: &mut SqliteConnection,
    turn: TurnId,
    entry: ContextStart,
    exit: ContextStart,
) -> StoreResult<()> {
    let id = blob(&turn);
    let (entry_root, entry_hold) = (optional_blob(entry.root.as_ref()), hold_column(entry.hold));
    let (exit_root, exit_hold) = (optional_blob(exit.root.as_ref()), hold_column(exit.hold));
    let changed = sqlx::query!(
        "UPDATE turns SET entry_root_id = ?1, entry_hold = ?2, exit_root_id = ?3, exit_hold = ?4
         WHERE turn_id = ?5",
        entry_root,
        entry_hold,
        exit_root,
        exit_hold,
        id,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    one_row(changed, ENTITY, "unknown turn")
}

pub(super) async fn end(conn: &mut SqliteConnection, ended: &TurnEnded) -> StoreResult<()> {
    let id = blob(&ended.event.turn_id);
    let state = ended.state().as_str();
    let class = ended.failure_class().map(FailureClass::as_str);
    let effects = ended.ending_effects().map(Effects::as_str);
    let rounds = i64::from(ended.event.rounds);
    let usage = UsageColumns::try_from(ended.event.usage)?;
    let active = optional_int(Some(ended.event.active_ms), "active_ms")?;
    let finished = seq(ended.finished_seq)?;
    let finished_at = ended.finished_at.unix_millis();
    let changed = sqlx::query!(
        "UPDATE turns SET state = ?1, failure_class = ?2, ending_effects = ?3, rounds = ?4,
           usage_input = ?5, usage_output = ?6, usage_reasoning = ?7, usage_cache_read = ?8,
           usage_cache_write = ?9, usage_cost = ?10, usage_upstream_cost = ?11, active_ms = ?12,
           finished_seq = ?13, finished_at = ?14
         WHERE turn_id = ?15 AND state = 'running'",
        state,
        class,
        effects,
        rounds,
        usage.input,
        usage.output,
        usage.reasoning,
        usage.cache_read,
        usage.cache_write,
        usage.cost,
        usage.upstream_cost,
        active,
        finished,
        finished_at,
        id,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    one_row(changed, ENTITY, "turn is not running")
}

/// Reads one turn.
pub(crate) async fn select_turn(
    conn: &mut SqliteConnection,
    turn: TurnId,
) -> StoreResult<Option<TurnRecord>> {
    let id = blob(&turn);
    let row = sqlx::query_as!(
        TurnRow,
        r#"SELECT turn_id, item_id, parent_turn_id, supersedes_turn_id, origin, depth, state,
                profile_id, provider_kind, model, mode, entry_root_id, entry_hold, exit_root_id,
                exit_hold, plan_id, failure_class, ending_effects, rounds,
                EXISTS (SELECT 1 FROM model_calls c WHERE c.turn_id = turns.turn_id AND c.status = 'ok')
                  AS "answered!: bool",
                usage_input, usage_output, usage_reasoning, usage_cache_read, usage_cache_write,
                usage_cost, usage_upstream_cost, active_ms, started_seq, finished_seq, started_at, finished_at, store_manifest,
                b.size AS "manifest_size?", turns.manifest_media_type AS "manifest_media_type?",
                seen_files, seen_media_type, seen_lost, s.size AS "seen_size?"
         FROM turns LEFT JOIN blobs b ON b.digest = turns.store_manifest
           LEFT JOIN blobs s ON s.digest = turns.seen_files WHERE turn_id = ?1"#,
        id,
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?;
    row.map(TurnRecord::try_from).transpose()
}

/// Reads how the parent of `turn` ended; `None` for a root turn.
pub(crate) async fn select_parent_turn(
    conn: &mut SqliteConnection,
    turn: TurnId,
) -> StoreResult<Option<ParentTurn>> {
    let id = blob(&turn);
    let parent = sqlx::query_scalar!("SELECT parent_turn_id FROM turns WHERE turn_id = ?1", id)
        .fetch_optional(&mut *conn)
        .await
        .sql(ENTITY)?
        .ok_or_else(|| not_found(ENTITY))?;
    let Some(parent) = parent else {
        return Ok(None);
    };
    let parent: TurnId = bytes_from(&parent, ENTITY, "parent")?;
    let id = blob(&parent);
    let omitted = sqlx::query_scalar!(
        r#"SELECT COALESCE(SUM(intent_count - admitted), 0) AS "omitted!: i64"
         FROM model_calls WHERE turn_id = ?1 AND admitted IS NOT NULL"#,
        id,
    )
    .fetch_one(&mut *conn)
    .await
    .sql(ENTITY)?;
    let record = select_turn(conn, parent)
        .await?
        .ok_or_else(|| corrupt(ENTITY, "parent"))?;
    Ok(Some(ParentTurn {
        turn: parent,
        state: record.state,
        failure_class: record.failure_class,
        effects: record.ending_effects,
        omitted_calls: u32::try_from(omitted).unwrap_or(u32::MAX),
    }))
}

/// Reads every turn in id order.
pub(crate) async fn read_all_turns(conn: &mut SqliteConnection) -> StoreResult<Vec<TurnRecord>> {
    let ids = sqlx::query_scalar!("SELECT turn_id FROM turns ORDER BY turn_id")
        .fetch_all(&mut *conn)
        .await
        .sql(ENTITY)?;
    let mut turns = Vec::with_capacity(ids.len());
    for id in ids {
        let id: TurnId = bytes_from(&id, ENTITY, "turn_id")?;
        turns.extend(select_turn(conn, id).await?);
    }
    Ok(turns)
}
