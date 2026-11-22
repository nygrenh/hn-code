//! Cursors, catalog rows and whole-master purge: the optional cache part.
use crate::prelude::*;

use client_state::{CachedCursor, CatalogKey, CatalogRow, CursorScope, MAX_CATALOG_ROW_BYTES};
use id_base::MasterId;

use crate::columns::{
    bounded, catalog_columns, catalog_key_from, cursor_columns, cursor_scope_from, int, u64_from,
};

struct CursorRow {
    scope: String,
    session_id: Vec<u8>,
    cursor: i64,
}

struct CatalogDbRow {
    scope: String,
    entity_id: Vec<u8>,
    change_seq: i64,
    row: Vec<u8>,
}

/// Stores `cursor` unless the stored one is higher; one statement, so two
/// writers never move it backwards.
pub(crate) async fn advance_cursor(
    conn: &mut SqliteConnection,
    master: MasterId,
    scope: CursorScope,
    cursor: u64,
    now: Timestamp,
) -> Result<(), Error> {
    let master_id = master.into_bytes().to_vec();
    let (scope, session_id) = cursor_columns(scope);
    let cursor = int(cursor, "cursor")?;
    let now = now.unix_millis();
    sqlx::query!(
        "INSERT INTO cursors (master_id, scope, session_id, cursor, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (master_id, scope, session_id) DO UPDATE SET
            cursor = excluded.cursor, updated_at = excluded.updated_at
         WHERE excluded.cursor > cursors.cursor",
        master_id,
        scope,
        session_id,
        cursor,
        now,
    )
    .execute(&mut *conn)
    .await
    .sql()?;
    Ok(())
}

/// Stores a row unless the cache holds one with a higher or equal `change_seq`.
pub(crate) async fn put_catalog(
    conn: &mut SqliteConnection,
    master: MasterId,
    row: &CatalogRow,
) -> Result<(), Error> {
    bounded(row.row.len(), MAX_CATALOG_ROW_BYTES, "row")?;
    let master_id = master.into_bytes().to_vec();
    let (scope, entity) = catalog_columns(row.key);
    let entity = entity.to_vec();
    let change_seq = int(row.change_seq, "change_seq")?;
    sqlx::query!(
        "INSERT INTO catalog_cache (master_id, scope, entity_id, change_seq, row)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (master_id, scope, entity_id) DO UPDATE SET
            change_seq = excluded.change_seq, row = excluded.row
         WHERE excluded.change_seq > catalog_cache.change_seq",
        master_id,
        scope,
        entity,
        change_seq,
        row.row,
    )
    .execute(&mut *conn)
    .await
    .sql()?;
    Ok(())
}

pub(crate) async fn remove_catalog(
    conn: &mut SqliteConnection,
    master: MasterId,
    key: CatalogKey,
) -> Result<(), Error> {
    let master_id = master.into_bytes().to_vec();
    let (scope, entity) = catalog_columns(key);
    let entity = entity.to_vec();
    sqlx::query!(
        "DELETE FROM catalog_cache WHERE master_id = ?1 AND scope = ?2 AND entity_id = ?3",
        master_id,
        scope,
        entity,
    )
    .execute(&mut *conn)
    .await
    .sql()?;
    Ok(())
}

/// Deletes the master's cursors, catalog rows and sessions (events cascade).
pub(crate) async fn purge(conn: &mut SqliteConnection, master: MasterId) -> Result<(), Error> {
    let master_id = master.into_bytes().to_vec();
    sqlx::query!("DELETE FROM cursors WHERE master_id = ?1", master_id)
        .execute(&mut *conn)
        .await
        .sql()?;
    sqlx::query!("DELETE FROM catalog_cache WHERE master_id = ?1", master_id)
        .execute(&mut *conn)
        .await
        .sql()?;
    sqlx::query!(
        "DELETE FROM cached_sessions WHERE master_id = ?1",
        master_id
    )
    .execute(&mut *conn)
    .await
    .sql()?;
    Ok(())
}

pub(crate) async fn cursors(
    conn: &mut SqliteConnection,
    master: MasterId,
) -> Result<Vec<CachedCursor>, Error> {
    let master_id = master.into_bytes().to_vec();
    let rows = sqlx::query_as!(
        CursorRow,
        "SELECT scope, session_id, cursor FROM cursors WHERE master_id = ?1
         ORDER BY scope, session_id",
        master_id
    )
    .fetch_all(&mut *conn)
    .await
    .sql()?;
    rows.into_iter()
        .map(|row| {
            Ok(CachedCursor {
                scope: cursor_scope_from(&row.scope, &row.session_id)?,
                cursor: u64_from(row.cursor, "cursor")?,
            })
        })
        .collect()
}

pub(crate) async fn catalog(
    conn: &mut SqliteConnection,
    master: MasterId,
) -> Result<Vec<CatalogRow>, Error> {
    let master_id = master.into_bytes().to_vec();
    let rows = sqlx::query_as!(
        CatalogDbRow,
        "SELECT scope, entity_id, change_seq, row FROM catalog_cache WHERE master_id = ?1
         ORDER BY scope, entity_id",
        master_id
    )
    .fetch_all(&mut *conn)
    .await
    .sql()?;
    rows.into_iter()
        .map(|row| {
            bounded(row.row.len(), MAX_CATALOG_ROW_BYTES, "row").stored("catalog row")?;
            Ok(CatalogRow {
                key: catalog_key_from(&row.scope, &row.entity_id)?,
                change_seq: u64_from(row.change_seq, "change_seq")?,
                row: row.row,
            })
        })
        .collect()
}
