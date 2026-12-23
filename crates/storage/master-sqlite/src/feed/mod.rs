//! Tombstones and the state-based feeds (S3-3 §2.3).
use crate::prelude::*;

use catalog::{
    AttentionEntry, CatalogChange, FeedChange, FeedCursor, FeedPage, FeedPosition, FeedRead,
    FeedResume, PageLimit, SessionLifecycle, TOMBSTONE_KEEP_NEWEST, Tombstone, TombstoneFloor,
    TombstoneRetention, TombstoneTarget,
};
use id_base::{ProfileId, SessionId};

use crate::{
    columns::{ActorColumns, actor_from, bytes_from, time_from},
    error::{corrupt, not_found},
    master::{position, take_seq},
    page::fetch_count,
    project,
    session::{attention_after, sessions_after},
};

const ENTITY: CatalogEntity = CatalogEntity::Tombstone;

/// A master before first start has empty feeds.
const EMPTY_POSITION: FeedPosition = FeedPosition::new(TombstoneFloor::MIN, FeedCursor::MIN);

/// One scanned row; `item` is `None` when it is hidden from this feed.
struct Scanned<T> {
    item: Option<T>,
    seq: ChangeSeq,
}

struct TombstoneRow {
    change_seq: i64,
    entity_id: Vec<u8>,
    removed_at: i64,
    removed_by_device: Option<Vec<u8>>,
    removed_by_kind: String,
    scope: String,
}

impl TryFrom<TombstoneRow> for Tombstone {
    type Error = catalog::Error;

    fn try_from(row: TombstoneRow) -> StoreResult<Self> {
        let id = bytes_from(row.entity_id, ENTITY, "entity_id")?;
        let target = match row.scope.as_str() {
            "session" => TombstoneTarget::Session(SessionId::from_bytes(id)),
            "profile" => TombstoneTarget::Profile(ProfileId::from_bytes(id)),
            _ => return Err(corrupt(ENTITY, "scope")),
        };
        Ok(Self {
            seq: ChangeSeq::try_from(row.change_seq).stored(ENTITY, "change_seq")?,
            target,
            removed_at: time_from(row.removed_at, ENTITY, "removed_at")?,
            removed_by: actor_from(
                &row.removed_by_kind,
                row.removed_by_device,
                ENTITY,
                "removed_by",
            )?,
        })
    }
}

impl SqliteMasterStore {
    pub(crate) async fn attention_feed_since(
        &self,
        cursor: FeedCursor,
        limit: PageLimit,
    ) -> StoreResult<FeedRead<AttentionEntry>> {
        let mut tx = self.begin_read().await?;
        if needs_snapshot(&mut tx, cursor).await? {
            return Ok(FeedRead::SnapshotRequired);
        }
        let mut scanned = Vec::new();
        for session in attention_after(&mut tx, cursor.get(), fetch_count(limit)).await? {
            let entry = session
                .attention_entry()
                .ok_or_else(|| corrupt(CatalogEntity::Session, "attention_seq"))?;
            // A deleting session reads as removed, so its attention is hidden too.
            let hidden = matches!(session.parts().lifecycle, SessionLifecycle::Deleting(_));
            scanned.push(Scanned {
                seq: entry.record.seq,
                item: (!hidden).then_some(entry),
            });
        }
        Ok(FeedRead::Changes(into_feed_page(scanned, cursor, limit)))
    }

    pub(crate) async fn prune_tombstones(
        &self,
        retention: TombstoneRetention,
    ) -> StoreResult<TombstoneFloor> {
        let mut tx = self.begin_write().await?;
        let floor = position(&mut tx)
            .await?
            .ok_or_else(|| not_found(CatalogEntity::Master))?
            .floor();
        let keep_newest = i64::try_from(TOMBSTONE_KEEP_NEWEST).unwrap_or(i64::MAX);
        let keep_after = retention.keep_after().unix_millis();
        let highest = sqlx::query_scalar!(
            r#"SELECT MAX(change_seq) AS "highest: i64" FROM catalog_tombstones
               WHERE removed_at < ?2 AND change_seq IN (
                 SELECT change_seq FROM catalog_tombstones
                 ORDER BY change_seq DESC LIMIT -1 OFFSET ?1)"#,
            keep_newest,
            keep_after,
        )
        .fetch_one(&mut *tx)
        .await
        .sql(ENTITY)?;
        let Some(highest) = highest else {
            return Ok(floor);
        };
        sqlx::query!(
            "DELETE FROM catalog_tombstones
             WHERE removed_at < ?2 AND change_seq IN (
               SELECT change_seq FROM catalog_tombstones
               ORDER BY change_seq DESC LIMIT -1 OFFSET ?1)",
            keep_newest,
            keep_after,
        )
        .execute(&mut *tx)
        .await
        .sql(ENTITY)?;
        let floor = floor.advanced_to(ChangeSeq::try_from(highest).stored(ENTITY, "change_seq")?);
        let stored_floor = floor.get();
        sqlx::query!(
            "UPDATE master_metadata SET tombstone_floor = ?1 WHERE singleton = 1",
            stored_floor,
        )
        .execute(&mut *tx)
        .await
        .sql(CatalogEntity::Master)?;
        tx.commit().await.sql(ENTITY)?;
        Ok(floor)
    }

    pub(crate) async fn session_list_feed_since(
        &self,
        cursor: FeedCursor,
        limit: PageLimit,
    ) -> StoreResult<FeedRead<FeedChange>> {
        let mut tx = self.begin_read().await?;
        if needs_snapshot(&mut tx, cursor).await? {
            return Ok(FeedRead::SnapshotRequired);
        }
        let after = cursor.get();
        let count = fetch_count(limit);
        let mut scanned = Vec::new();
        for project in project::changed_after(&mut tx, after, count).await? {
            scanned.push(Scanned {
                seq: project.change_seq,
                item: Some(FeedChange {
                    seq: project.change_seq,
                    change: CatalogChange::ProjectUpsert(Box::new(project)),
                }),
            });
        }
        for session in sessions_after(&mut tx, after, count).await? {
            scanned.push(Scanned {
                seq: session.parts().change_seq,
                item: session.feed_change(),
            });
        }
        for (seq, session_id) in session_tombstones_after(&mut tx, after, count).await? {
            scanned.push(Scanned {
                seq,
                item: Some(FeedChange {
                    seq,
                    change: CatalogChange::SessionRemoved(session_id),
                }),
            });
        }
        scanned.sort_by_key(|row| row.seq);
        Ok(FeedRead::Changes(into_feed_page(scanned, cursor, limit)))
    }
}

/// Writes a tombstone with a fresh seq.
pub(crate) async fn insert_tombstone(
    conn: &mut SqliteConnection,
    target: TombstoneTarget,
    removed_at: Timestamp,
    removed_by: Actor,
) -> StoreResult<Tombstone> {
    let seq = take_seq(conn).await?;
    let (scope, id) = match &target {
        TombstoneTarget::Session(id) => ("session", id.as_bytes().as_slice()),
        TombstoneTarget::Profile(id) => ("profile", id.as_bytes().as_slice()),
    };
    let stored_seq = seq.get();
    let at = removed_at.unix_millis();
    let by = ActorColumns::from(removed_by);
    sqlx::query!(
        "INSERT INTO catalog_tombstones (change_seq, scope, entity_id, removed_at, removed_by_kind,
            removed_by_device)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        stored_seq,
        scope,
        id,
        at,
        by.kind,
        by.device,
    )
    .execute(conn)
    .await
    .sql(ENTITY)?;
    Ok(Tombstone {
        seq,
        target,
        removed_at,
        removed_by,
    })
}

fn into_feed_page<T>(
    mut scanned: Vec<Scanned<T>>,
    cursor: FeedCursor,
    limit: PageLimit,
) -> FeedPage<T> {
    let more = scanned.len() > usize::from(limit.get());
    scanned.truncate(usize::from(limit.get()));
    let next = scanned
        .last()
        .map_or(cursor, |row| FeedCursor::from(row.seq));
    FeedPage {
        items: scanned.into_iter().filter_map(|row| row.item).collect(),
        next,
        more,
    }
}

async fn needs_snapshot(conn: &mut SqliteConnection, cursor: FeedCursor) -> StoreResult<bool> {
    let position = position(conn).await?.unwrap_or(EMPTY_POSITION);
    Ok(position.resume(cursor) == FeedResume::SnapshotRequired)
}

async fn session_tombstones_after(
    conn: &mut SqliteConnection,
    after: i64,
    count: i64,
) -> StoreResult<Vec<(ChangeSeq, SessionId)>> {
    let rows = sqlx::query_as!(
        TombstoneRow,
        r#"SELECT change_seq AS "change_seq!", scope, entity_id, removed_at, removed_by_kind,
            removed_by_device
           FROM catalog_tombstones WHERE scope = 'session' AND change_seq > ?1
           ORDER BY change_seq LIMIT ?2"#,
        after,
        count,
    )
    .fetch_all(conn)
    .await
    .sql(ENTITY)?;
    rows.into_iter()
        .map(|row| {
            let tombstone = Tombstone::try_from(row)?;
            match tombstone.target {
                TombstoneTarget::Session(id) => Ok((tombstone.seq, id)),
                TombstoneTarget::Profile(_) => Err(corrupt(ENTITY, "scope")),
            }
        })
        .collect()
}
