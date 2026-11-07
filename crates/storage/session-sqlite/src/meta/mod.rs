//! The `session_meta` singleton.
use crate::prelude::*;

use session::SessionMeta;

use crate::{
    SqliteSessionDb,
    columns::{ActorColumns, actor_from, blob, bytes_from, time_from},
    error::corrupt,
};

const ENTITY: SessionEntity = SessionEntity::Session;

struct MetaRow {
    session_id: Vec<u8>,
    master_id: Vec<u8>,
    project_id: Vec<u8>,
    created_at: i64,
    created_by_kind: String,
    created_by_device: Option<Vec<u8>>,
}

impl TryFrom<MetaRow> for SessionMeta {
    type Error = session::Error;

    fn try_from(row: MetaRow) -> StoreResult<Self> {
        Ok(Self {
            session_id: bytes_from(&row.session_id, ENTITY, "session_id")?,
            master_id: bytes_from(&row.master_id, ENTITY, "master_id")?,
            project_id: bytes_from(&row.project_id, ENTITY, "project_id")?,
            created_at: time_from(row.created_at, ENTITY, "created_at")?,
            created_by: actor_from(
                &row.created_by_kind,
                row.created_by_device.as_deref(),
                ENTITY,
                "created_by",
            )?,
        })
    }
}

/// Inserts `session_meta`.
pub(crate) async fn insert_meta(
    conn: &mut SqliteConnection,
    meta: &SessionMeta,
) -> StoreResult<()> {
    let session_id = blob(&meta.session_id);
    let master_id = blob(&meta.master_id);
    let project_id = blob(&meta.project_id);
    let created_at = meta.created_at.unix_millis();
    let actor = ActorColumns::from(meta.created_by);
    sqlx::query!(
        "INSERT INTO session_meta
           (singleton, session_id, master_id, project_id, event_format, created_at,
            created_by_kind, created_by_device)
         VALUES (1, ?1, ?2, ?3, 1, ?4, ?5, ?6)",
        session_id,
        master_id,
        project_id,
        created_at,
        actor.kind,
        actor.device,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

/// Reads `session_meta`.
pub(crate) async fn select_meta(conn: &mut SqliteConnection) -> StoreResult<SessionMeta> {
    let row = sqlx::query_as!(
        MetaRow,
        "SELECT session_id, master_id, project_id, created_at, created_by_kind, created_by_device
         FROM session_meta"
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?;
    row.ok_or_else(|| corrupt(ENTITY, "session_meta"))?
        .try_into()
}

impl SqliteSessionDb {
    pub(crate) async fn read_meta(&self) -> StoreResult<SessionMeta> {
        let mut tx = self.begin_read().await?;
        select_meta(&mut tx).await
    }
}
