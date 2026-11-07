//! Queue tables, derived from each commit's `QueueWrite`s (S3-3 §3.3).
use crate::prelude::*;

use event_records::StopTarget;
use id_base::ItemId;
use session::{
    ConflictCurrent, QUEUE_CHANGE_RETENTION, QueueChange, QueueDelta, QueueMeta, QueueRead,
    QueueSnapshot, QueueWrite, SessionLimit,
};
use work_queue::{ItemRevision, Lane, QueueChangeKind, WorkItem};

use crate::{
    SqliteSessionDb,
    columns::{ActorColumns, blob, bytes_from, int, int_from, stored_state_from},
    error::{conflict, corrupt, limit_exceeded},
};

pub(crate) use item::{read_item, read_last_terminal, read_latest_submitted, read_live_items};

use item::{insert_item, update_item, vacate_position};

mod item;
mod payload;
mod resource;

const ENTITY: SessionEntity = SessionEntity::WorkItem;
/// The `payload_bytes` bound of `work_items`.
const MAX_PAYLOAD_BYTES: u64 = 8 * 1024 * 1024;

/// Inserts the `queue_meta` row of a new session.
pub(crate) async fn insert_queue_meta(conn: &mut SqliteConnection) -> StoreResult<()> {
    sqlx::query!(
        "INSERT INTO queue_meta (singleton, revision, next_change_seq, change_floor)
         VALUES (1, 0, 1, 0)"
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

async fn read_meta(conn: &mut SqliteConnection) -> StoreResult<QueueMeta> {
    let row = sqlx::query!("SELECT revision, next_change_seq, change_floor FROM queue_meta")
        .fetch_optional(&mut *conn)
        .await
        .sql(ENTITY)?
        .ok_or_else(|| corrupt(ENTITY, "queue_meta"))?;
    Ok(QueueMeta {
        revision: int_from(row.revision, ENTITY, "revision")?,
        next_change_seq: int_from(row.next_change_seq, ENTITY, "next_change_seq")?,
        change_floor: int_from(row.change_floor, ENTITY, "change_floor")?,
    })
}

/// Reads `queue_meta`, for the snapshot an opening actor loads.
pub(crate) async fn select_meta(conn: &mut SqliteConnection) -> StoreResult<QueueMeta> {
    read_meta(conn).await
}

/// Applies the writes in order and returns the `change_seq` of each.
pub(crate) async fn apply_writes(
    conn: &mut SqliteConnection,
    writes: &[QueueWrite],
) -> StoreResult<Vec<u64>> {
    if writes.is_empty() {
        return Ok(Vec::new());
    }
    let meta = read_meta(conn).await?;
    vacate_moved(conn, writes).await?;
    let mut next = meta.next_change_seq;
    let mut seqs = Vec::with_capacity(writes.len());
    for write in writes {
        apply_write(conn, write, next).await?;
        seqs.push(next);
        next = next
            .checked_add(1)
            .ok_or_else(|| corrupt(ENTITY, "next_change_seq"))?;
    }
    let revision = int(meta.revision.saturating_add(1), "revision")?;
    let next = int(next, "next_change_seq")?;
    sqlx::query!(
        "UPDATE queue_meta SET revision = ?1, next_change_seq = ?2",
        revision,
        next,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    prune_changes(conn).await.map(|()| seqs)
}

/// Frees the positions of a renumbered lane, because the lane order index is checked per
/// statement while neighbours swap positions.
async fn vacate_moved(conn: &mut SqliteConnection, writes: &[QueueWrite]) -> StoreResult<()> {
    let moved = writes
        .iter()
        .filter(|write| write.mutation.change() == QueueChangeKind::Moved);
    if moved.clone().count() < 2 {
        return Ok(());
    }
    for (index, write) in moved.enumerate() {
        let scratch = i64::MIN.saturating_add(int(index as u64, "position")?);
        vacate_position(conn, write.mutation.item().id(), scratch).await?;
    }
    Ok(())
}

async fn apply_write(
    conn: &mut SqliteConnection,
    write: &QueueWrite,
    change_seq: u64,
) -> StoreResult<()> {
    let item = write.mutation.item();
    if item.payload().payload_bytes() > MAX_PAYLOAD_BYTES {
        return Err(limit_exceeded(SessionLimit::Queue));
    }
    let change = write.mutation.change();
    let id = blob(&item.id());
    let stored = sqlx::query_scalar!(
        "SELECT item_revision FROM work_items WHERE item_id = ?1",
        id
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?;
    let born = change == QueueChangeKind::Enqueued || item.lane() == &Lane::Control;
    match (stored, born) {
        (None, true) => insert_item(conn, write, change_seq).await?,
        (None, false) => return Err(corrupt(ENTITY, "unknown item")),
        (Some(_), true) => {
            return Err(conflict(
                ENTITY,
                "item_id",
                ConflictCurrent::Unspecified,
                "the item already exists",
            ));
        }
        (Some(stored), false) => {
            check_revision(stored, item, change)?;
            update_item(conn, write, change_seq).await?;
        }
    }
    insert_change(conn, write, change_seq).await
}

/// A write advances the revision by one; only a renumbered neighbour keeps it.
fn check_revision(stored: i64, item: &WorkItem, change: QueueChangeKind) -> StoreResult<()> {
    let next = i64::from(item.revision().get());
    if next == stored.saturating_add(1) || (next == stored && change == QueueChangeKind::Moved) {
        return Ok(());
    }
    let current = u32::try_from(stored)
        .ok()
        .and_then(|stored| ItemRevision::new(stored).ok())
        .ok_or_else(|| corrupt(ENTITY, "item_revision"))?;
    Err(conflict(
        ENTITY,
        "item_revision",
        ConflictCurrent::ItemRevision(current),
        "the item changed since this edit was planned",
    ))
}

async fn insert_change(
    conn: &mut SqliteConnection,
    write: &QueueWrite,
    change_seq: u64,
) -> StoreResult<()> {
    let change_seq = int(change_seq, "change_seq")?;
    let item = write.mutation.item();
    let id = blob(&item.id());
    let change = write.mutation.change().as_str();
    let revision = i64::from(item.revision().get());
    let by = write.mutation.attribution();
    let actor = ActorColumns::from(by.by);
    let at = by.at.unix_millis();
    sqlx::query!(
        "INSERT INTO queue_changes (change_seq, item_id, change, item_revision, by_kind, by_device, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        change_seq,
        id,
        change,
        revision,
        actor.kind,
        actor.device,
        at,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

/// Keeps the newest changes; the floor records the highest one pruned.
async fn prune_changes(conn: &mut SqliteConnection) -> StoreResult<()> {
    let retention = i64::from(QUEUE_CHANGE_RETENTION);
    let floor = sqlx::query_scalar!(
        "SELECT change_seq FROM queue_changes ORDER BY change_seq DESC LIMIT 1 OFFSET ?1",
        retention,
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?;
    let Some(floor) = floor else {
        return Ok(());
    };
    sqlx::query!("DELETE FROM queue_changes WHERE change_seq <= ?1", floor)
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!(
        "UPDATE queue_meta SET change_floor = max(change_floor, ?1)",
        floor,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

impl SqliteSessionDb {
    pub(crate) async fn queue_since(&self, change_seq: u64) -> StoreResult<QueueRead> {
        let mut tx = self.begin_read().await?;
        let meta = read_meta(&mut tx).await?;
        if change_seq < meta.change_floor {
            return Ok(QueueRead::SnapshotRequired);
        }
        let cursor = int(change_seq, "change_seq")?;
        let rows = sqlx::query!(
            "SELECT item_id, change_seq FROM work_items WHERE change_seq > ?1 ORDER BY change_seq",
            cursor,
        )
        .fetch_all(&mut *tx)
        .await
        .sql(ENTITY)?;
        let mut changes = Vec::with_capacity(rows.len());
        for row in rows {
            let id: ItemId = bytes_from(&row.item_id, ENTITY, "item_id")?;
            let item = read_item(&mut tx, id)
                .await?
                .ok_or_else(|| corrupt(ENTITY, "item_id"))?;
            changes.push(QueueChange {
                change_seq: int_from(row.change_seq, ENTITY, "change_seq")?,
                item,
            });
        }
        Ok(QueueRead::Delta(QueueDelta { changes }))
    }

    pub(crate) async fn snapshot_queue(&self, recent_terminal: u32) -> StoreResult<QueueSnapshot> {
        let mut tx = self.begin_read().await?;
        let meta = read_meta(&mut tx).await?;
        let mut items = read_live_items(&mut tx).await?;
        let limit = i64::from(recent_terminal);
        let terminal = sqlx::query_scalar!(
            "SELECT item_id FROM work_items WHERE finished_at IS NOT NULL
             ORDER BY change_seq DESC LIMIT ?1",
            limit,
        )
        .fetch_all(&mut *tx)
        .await
        .sql(ENTITY)?;
        for id in terminal.into_iter().rev() {
            let id: ItemId = bytes_from(&id, ENTITY, "item_id")?;
            items.extend(read_item(&mut tx, id).await?);
        }
        Ok(QueueSnapshot { meta, items })
    }

    pub(crate) async fn read_work_item(&self, item: ItemId) -> StoreResult<Option<WorkItem>> {
        let mut tx = self.begin_read().await?;
        read_item(&mut tx, item).await
    }

    pub(crate) async fn read_stop_targets(
        &self,
        stop_item: ItemId,
    ) -> StoreResult<Vec<StopTarget>> {
        let mut tx = self.begin_read().await?;
        let id = blob(&stop_item);
        let rows = sqlx::query!(
            "SELECT target_item_id, prior_state, resulting_state FROM stop_targets
             WHERE stop_item_id = ?1 ORDER BY target_item_id",
            id,
        )
        .fetch_all(&mut *tx)
        .await
        .sql(ENTITY)?;
        rows.into_iter()
            .map(|row| {
                Ok(StopTarget {
                    item_id: bytes_from(&row.target_item_id, ENTITY, "target_item_id")?,
                    prior: stored_state_from(&row.prior_state)?,
                    result: stored_state_from(&row.resulting_state)?,
                })
            })
            .collect()
    }
}
