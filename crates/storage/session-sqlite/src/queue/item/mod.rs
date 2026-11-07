//! `work_items`: the row image of a `WorkItem`, both ways.
use crate::prelude::*;

use id_base::{ItemId, TurnId};
use session::QueueWrite;
use work_queue::{
    Attribution, Delivery, EndedBy, FailureMessage, ItemKind, ItemRevision, ItemState, Lane,
    LaneKind, LanePosition, QueueChangeKind, StateKind, TurnOverrides, WorkItem, WorkItemParts,
};

use crate::{
    columns::{
        ActorColumns, actor_from, blob, bytes_from, int, int_from, optional_actor_from,
        optional_blob, optional_bytes_from, optional_seq, optional_text_from, optional_time_from,
        text_from, time_from,
    },
    error::corrupt,
};

use super::{
    payload::{delete_payload, insert_payload, read_payload},
    resource::{delete_resources, insert_resources, read_resources},
};

const ENTITY: SessionEntity = SessionEntity::WorkItem;

struct ItemRow {
    item_id: Vec<u8>,
    lane_kind: String,
    lane_key: String,
    kind: String,
    state: String,
    position: i64,
    steer: i64,
    profile_override: Option<Vec<u8>>,
    mode_override: Option<String>,
    retry_of: Option<Vec<u8>>,
    item_revision: i64,
    submitted_by_kind: String,
    submitted_by_device: Option<Vec<u8>>,
    submitted_at: i64,
    edited_by_kind: Option<String>,
    edited_by_device: Option<Vec<u8>>,
    edited_at: Option<i64>,
    claimed_at: Option<i64>,
    cancel_requested_at: Option<i64>,
    finished_at: Option<i64>,
    failure_class: Option<String>,
    failure_message: Option<String>,
    interrupted_effects: Option<String>,
    interrupt_reason: Option<String>,
    ended_by_item: Option<Vec<u8>>,
    ended_by_kind: Option<String>,
    ended_by_device: Option<Vec<u8>>,
    delivered_turn_id: Option<Vec<u8>>,
}

impl ItemRow {
    fn state(&self) -> StoreResult<ItemState> {
        let ended_by = || -> StoreResult<EndedBy> {
            let actor = optional_actor_from(
                self.ended_by_kind.as_deref(),
                self.ended_by_device.as_deref(),
                ENTITY,
                "ended_by",
            )?
            .ok_or_else(|| corrupt(ENTITY, "ended_by"))?;
            Ok(EndedBy {
                actor,
                stop_item: optional_bytes_from(
                    self.ended_by_item.as_deref(),
                    ENTITY,
                    "ended_by_item",
                )?,
            })
        };
        Ok(
            match text_from::<StateKind>(&self.state, ENTITY, "state")? {
                StateKind::Queued => ItemState::Queued,
                StateKind::Running => ItemState::Running,
                StateKind::Stopping => ItemState::Stopping,
                StateKind::Succeeded => ItemState::Succeeded,
                StateKind::Failed => ItemState::Failed {
                    class: optional_text_from(
                        self.failure_class.as_deref(),
                        ENTITY,
                        "failure_class",
                    )?
                    .ok_or_else(|| corrupt(ENTITY, "failure_class"))?,
                    message: self
                        .failure_message
                        .as_deref()
                        .map(FailureMessage::truncated),
                },
                StateKind::Stopped => ItemState::Stopped { by: ended_by()? },
                StateKind::Interrupted => ItemState::Interrupted {
                    effects: optional_text_from(
                        self.interrupted_effects.as_deref(),
                        ENTITY,
                        "interrupted_effects",
                    )?
                    .ok_or_else(|| corrupt(ENTITY, "interrupted_effects"))?,
                    reason: optional_text_from(
                        self.interrupt_reason.as_deref(),
                        ENTITY,
                        "interrupt_reason",
                    )?
                    .ok_or_else(|| corrupt(ENTITY, "interrupt_reason"))?,
                },
                StateKind::Cancelled => ItemState::Cancelled { by: ended_by()? },
                StateKind::Delivered => {
                    let turn: Option<TurnId> = optional_bytes_from(
                        self.delivered_turn_id.as_deref(),
                        ENTITY,
                        "delivered_turn_id",
                    )?;
                    ItemState::Delivered {
                        turn: turn.ok_or_else(|| corrupt(ENTITY, "delivered_turn_id"))?,
                    }
                }
            },
        )
    }
}

/// The columns a state fills.
struct StateColumns {
    state: &'static str,
    failure_class: Option<&'static str>,
    failure_message: Option<String>,
    interrupted_effects: Option<&'static str>,
    interrupt_reason: Option<&'static str>,
    ended_by_item: Option<Vec<u8>>,
    ended_by: ActorColumns,
    delivered_turn_id: Option<Vec<u8>>,
}

impl From<&ItemState> for StateColumns {
    fn from(state: &ItemState) -> Self {
        let mut columns = Self {
            state: state.kind().as_str(),
            failure_class: None,
            failure_message: None,
            interrupted_effects: None,
            interrupt_reason: None,
            ended_by_item: None,
            ended_by: ActorColumns::from(None),
            delivered_turn_id: None,
        };
        match state {
            ItemState::Queued | ItemState::Running | ItemState::Stopping | ItemState::Succeeded => {
            }
            ItemState::Failed { class, message } => {
                columns.failure_class = Some(class.as_str());
                columns.failure_message =
                    message.as_ref().map(|message| message.as_str().to_owned());
            }
            ItemState::Stopped { by } | ItemState::Cancelled { by } => {
                columns.ended_by_item = optional_blob(by.stop_item.as_ref());
                columns.ended_by = ActorColumns::from(by.actor);
            }
            ItemState::Interrupted { effects, reason } => {
                columns.interrupted_effects = Some(effects.as_str());
                columns.interrupt_reason = Some(reason.as_str());
            }
            ItemState::Delivered { turn } => columns.delivered_turn_id = Some(blob(turn)),
        }
        columns
    }
}

/// Inserts a new row with its payload and resources.
pub(super) async fn insert_item(
    conn: &mut SqliteConnection,
    write: &QueueWrite,
    change_seq: u64,
) -> StoreResult<()> {
    let item = write.mutation.item();
    let id = blob(&item.id());
    let lane_kind = item.lane().kind().as_str();
    let lane_key = item.lane().key_str();
    let kind = item.kind().as_str();
    let state = StateColumns::from(item.state());
    let position = item.position().get();
    let steer = i64::from(item.delivery() == Delivery::Steer);
    let profile = optional_blob(item.overrides().profile.as_ref());
    let mode = item.overrides().mode.map(work_queue::Mode::as_str);
    let retry_of = optional_blob(item.retry_of().as_ref());
    let revision = i64::from(item.revision().get());
    let bytes = int(item.payload().payload_bytes(), "payload_bytes")?;
    let submitted = item.submitted();
    let submitted_by = ActorColumns::from(submitted.by);
    let submitted_at = submitted.at.unix_millis();
    let edited_by = ActorColumns::from(item.edited().map(|edited| edited.by));
    let edited_at = item.edited().map(|edited| edited.at.unix_millis());
    let claimed_at = item.claimed_at().map(Timestamp::unix_millis);
    let cancel_at = item.cancel_requested_at().map(Timestamp::unix_millis);
    let finished_at = item.finished_at().map(Timestamp::unix_millis);
    let claim_seq = optional_seq(write.claim_seq)?;
    let terminal_seq = optional_seq(write.terminal_seq)?;
    let change_seq = int(change_seq, "change_seq")?;
    sqlx::query!(
        "INSERT INTO work_items
           (item_id, lane_kind, lane_key, kind, state, position, steer, profile_override,
            mode_override, retry_of, item_revision, payload_bytes, submitted_by_kind,
            submitted_by_device, submitted_at, edited_by_kind, edited_by_device, edited_at,
            claimed_at, cancel_requested_at, finished_at, claim_seq, terminal_seq, failure_class,
            failure_message, interrupted_effects, interrupt_reason, ended_by_item, ended_by_kind,
            ended_by_device, delivered_turn_id, change_seq)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
                 ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32)",
        id,
        lane_kind,
        lane_key,
        kind,
        state.state,
        position,
        steer,
        profile,
        mode,
        retry_of,
        revision,
        bytes,
        submitted_by.kind,
        submitted_by.device,
        submitted_at,
        edited_by.kind,
        edited_by.device,
        edited_at,
        claimed_at,
        cancel_at,
        finished_at,
        claim_seq,
        terminal_seq,
        state.failure_class,
        state.failure_message,
        state.interrupted_effects,
        state.interrupt_reason,
        state.ended_by_item,
        state.ended_by.kind,
        state.ended_by.device,
        state.delivered_turn_id,
        change_seq,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    insert_payload(conn, item.id(), item.payload()).await?;
    insert_resources(conn, item.id(), item.resources()).await
}

/// Updates an existing row; a replaced payload swaps its side-table rows.
pub(super) async fn update_item(
    conn: &mut SqliteConnection,
    write: &QueueWrite,
    change_seq: u64,
) -> StoreResult<()> {
    let item = write.mutation.item();
    let id = blob(&item.id());
    let kind = item.kind().as_str();
    let state = StateColumns::from(item.state());
    let position = item.position().get();
    let steer = i64::from(item.delivery() == Delivery::Steer);
    let profile = optional_blob(item.overrides().profile.as_ref());
    let mode = item.overrides().mode.map(work_queue::Mode::as_str);
    let revision = i64::from(item.revision().get());
    let bytes = int(item.payload().payload_bytes(), "payload_bytes")?;
    let edited_by = ActorColumns::from(item.edited().map(|edited| edited.by));
    let edited_at = item.edited().map(|edited| edited.at.unix_millis());
    let claimed_at = item.claimed_at().map(Timestamp::unix_millis);
    let cancel_at = item.cancel_requested_at().map(Timestamp::unix_millis);
    let finished_at = item.finished_at().map(Timestamp::unix_millis);
    let claim_seq = optional_seq(write.claim_seq)?;
    let terminal_seq = optional_seq(write.terminal_seq)?;
    let change_seq = int(change_seq, "change_seq")?;
    if write.mutation.change() == QueueChangeKind::Replaced {
        delete_payload(conn, item.id()).await?;
        delete_resources(conn, item.id()).await?;
    }
    sqlx::query!(
        "UPDATE work_items SET kind = ?1, state = ?2, position = ?3, steer = ?4,
           profile_override = ?5, mode_override = ?6, item_revision = ?7, payload_bytes = ?8,
           edited_by_kind = ?9, edited_by_device = ?10, edited_at = ?11, claimed_at = ?12,
           cancel_requested_at = ?13, finished_at = ?14,
           claim_seq = COALESCE(?15, claim_seq), terminal_seq = COALESCE(?16, terminal_seq),
           failure_class = ?17, failure_message = ?18, interrupted_effects = ?19,
           interrupt_reason = ?20, ended_by_item = ?21, ended_by_kind = ?22, ended_by_device = ?23,
           delivered_turn_id = ?24, change_seq = ?25
         WHERE item_id = ?26",
        kind,
        state.state,
        position,
        steer,
        profile,
        mode,
        revision,
        bytes,
        edited_by.kind,
        edited_by.device,
        edited_at,
        claimed_at,
        cancel_at,
        finished_at,
        claim_seq,
        terminal_seq,
        state.failure_class,
        state.failure_message,
        state.interrupted_effects,
        state.interrupt_reason,
        state.ended_by_item,
        state.ended_by.kind,
        state.ended_by.device,
        state.delivered_turn_id,
        change_seq,
        id,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    if write.mutation.change() == QueueChangeKind::Replaced {
        insert_payload(conn, item.id(), item.payload()).await?;
        insert_resources(conn, item.id(), item.resources()).await?;
    }
    Ok(())
}

/// Parks a row on a scratch position while its lane is renumbered.
pub(super) async fn vacate_position(
    conn: &mut SqliteConnection,
    item: ItemId,
    scratch: i64,
) -> StoreResult<()> {
    let id = blob(&item);
    sqlx::query!(
        "UPDATE work_items SET position = ?1 WHERE item_id = ?2",
        scratch,
        id,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

/// Reads one item with its payload and resources.
pub(crate) async fn read_item(
    conn: &mut SqliteConnection,
    item: ItemId,
) -> StoreResult<Option<WorkItem>> {
    let id = blob(&item);
    let row = sqlx::query_as!(
        ItemRow,
        "SELECT item_id, lane_kind, lane_key, kind, state, position, steer, profile_override,
                mode_override, retry_of, item_revision, submitted_by_kind, submitted_by_device,
                submitted_at, edited_by_kind, edited_by_device, edited_at, claimed_at,
                cancel_requested_at, finished_at, failure_class, failure_message,
                interrupted_effects, interrupt_reason, ended_by_item, ended_by_kind,
                ended_by_device, delivered_turn_id
         FROM work_items WHERE item_id = ?1",
        id,
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let item_kind: ItemKind = text_from(&row.kind, ENTITY, "kind")?;
    let payload = read_payload(conn, item, item_kind).await?;
    let resources = read_resources(conn, item).await?;
    let lane_kind: LaneKind = text_from(&row.lane_kind, ENTITY, "lane_kind")?;
    let revision: u32 = int_from(row.item_revision, ENTITY, "item_revision")?;
    let state = row.state()?;
    let edited_by = optional_actor_from(
        row.edited_by_kind.as_deref(),
        row.edited_by_device.as_deref(),
        ENTITY,
        "edited_by",
    )?;
    let edited_at = optional_time_from(row.edited_at, ENTITY, "edited_at")?;
    let edited = match (edited_by, edited_at) {
        (None, None) => None,
        (Some(by), Some(at)) => Some(Attribution { by, at }),
        _ => return Err(corrupt(ENTITY, "edited_by")),
    };
    let parts = WorkItemParts {
        id: bytes_from(&row.item_id, ENTITY, "item_id")?,
        lane: Lane::new(lane_kind, &row.lane_key).stored(ENTITY, "lane_key")?,
        payload,
        state,
        position: LanePosition::new(row.position),
        delivery: match row.steer {
            0 => Delivery::NextTurn,
            1 => Delivery::Steer,
            _ => return Err(corrupt(ENTITY, "steer")),
        },
        overrides: TurnOverrides {
            profile: optional_bytes_from(
                row.profile_override.as_deref(),
                ENTITY,
                "profile_override",
            )?,
            mode: optional_text_from(row.mode_override.as_deref(), ENTITY, "mode_override")?,
        },
        retry_of: optional_bytes_from(row.retry_of.as_deref(), ENTITY, "retry_of")?,
        revision: ItemRevision::new(revision).stored(ENTITY, "item_revision")?,
        resources,
        submitted: Attribution {
            by: actor_from(
                &row.submitted_by_kind,
                row.submitted_by_device.as_deref(),
                ENTITY,
                "submitted_by",
            )?,
            at: time_from(row.submitted_at, ENTITY, "submitted_at")?,
        },
        edited,
        claimed_at: optional_time_from(row.claimed_at, ENTITY, "claimed_at")?,
        cancel_requested_at: optional_time_from(
            row.cancel_requested_at,
            ENTITY,
            "cancel_requested_at",
        )?,
        finished_at: optional_time_from(row.finished_at, ENTITY, "finished_at")?,
    };
    WorkItem::try_from(parts).stored(ENTITY, "row").map(Some)
}

/// Reads the non-terminal items in id order.
pub(crate) async fn read_live_items(conn: &mut SqliteConnection) -> StoreResult<Vec<WorkItem>> {
    let ids = sqlx::query_scalar!(
        "SELECT item_id FROM work_items WHERE state IN ('queued','running','stopping')
         ORDER BY item_id"
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    let mut items = Vec::with_capacity(ids.len());
    for id in ids {
        let id: ItemId = bytes_from(&id, ENTITY, "item_id")?;
        items.extend(read_item(conn, id).await?);
    }
    Ok(items)
}

/// Reads the newest terminal turn- or workspace-lane item, for the error mark.
pub(crate) async fn read_last_terminal(
    conn: &mut SqliteConnection,
) -> StoreResult<Option<WorkItem>> {
    let id = sqlx::query_scalar!(
        "SELECT item_id FROM work_items
         WHERE finished_at IS NOT NULL AND lane_kind IN ('turn','workspace')
         ORDER BY finished_at DESC, change_seq DESC LIMIT 1"
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?;
    let Some(id) = id else {
        return Ok(None);
    };
    let id: ItemId = bytes_from(&id, ENTITY, "item_id")?;
    read_item(conn, id).await
}

/// Reads when the latest non-control item was submitted, for the error mark.
pub(crate) async fn read_latest_submitted(
    conn: &mut SqliteConnection,
) -> StoreResult<Option<Timestamp>> {
    let at = sqlx::query_scalar!(
        r#"SELECT max(submitted_at) AS "at: i64" FROM work_items WHERE lane_kind <> 'control'"#
    )
    .fetch_one(&mut *conn)
    .await
    .sql(ENTITY)?;
    optional_time_from(at, ENTITY, "submitted_at")
}
