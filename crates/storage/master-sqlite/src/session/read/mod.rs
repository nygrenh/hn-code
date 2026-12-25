//! Session index reads.
use crate::prelude::*;

use catalog::{
    ArchivedFilter, AttentionEntry, Page, PageLimit, SessionFilter, SessionIndexEntry,
    SessionPageCursor, TitleSearch,
};
use id_base::{ProjectId, SessionId};

use crate::{
    error::{corrupt, not_found},
    page::{fetch_count, into_page, list_count},
    session::row::SessionRow,
};

const ENTITY: CatalogEntity = CatalogEntity::Session;

/// Generates a session select with `$tail` after the `FROM`.
macro_rules! select_sessions {
    ($tail:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query_as!(
            SessionRow,
            r#"SELECT session_id AS "session_id!", project_id, lifecycle, availability,
                availability_reason, title, title_source, status, error_reason, mode,
                default_profile_id, queued_count, pending_approval_id, attention_kind,
                attention_turn_id, attention_at, attention_seq, attention_approval_id,
                attention_choice_id, attention_plan_id, attention_detail, last_resolved_approval_id,
                last_resolved_outcome, last_resolved_by, last_resolved_choice_id, last_resolved_plan_id,
                pending_approvals, pending_choice_id, last_activity_at, indexed_through_seq,
                summary_version, open_epoch, created_by_kind, created_by_device, created_at,
                archived_at, archived_by_kind, archived_by_device, delete_requested_at,
                deleted_by_kind, deleted_by_device, change_seq
               FROM sessions "# + $tail
            $(, $arg)*
        )
    };
}

impl SqliteMasterStore {
    pub(crate) async fn get_session(
        &self,
        session_id: SessionId,
    ) -> StoreResult<SessionIndexEntry> {
        let mut tx = self.begin_read().await?;
        load_required(&mut tx, session_id).await
    }

    pub(crate) async fn list_attention(
        &self,
        after: Option<ChangeSeq>,
        limit: PageLimit,
    ) -> StoreResult<Page<AttentionEntry, ChangeSeq>> {
        let mut tx = self.begin_read().await?;
        let after = after.map_or(0, ChangeSeq::get);
        let count = fetch_count(limit);
        let rows = select_sessions!(
            "WHERE attention_kind <> 'none' AND attention_seq > ?1
                AND lifecycle IN ('active', 'archived')
             ORDER BY attention_seq LIMIT ?2",
            after,
            count,
        )
        .fetch_all(&mut *tx)
        .await
        .sql(ENTITY)?;
        let entries = rows
            .into_iter()
            .map(|row| {
                SessionIndexEntry::try_from(row)?
                    .attention_entry()
                    .ok_or_else(|| corrupt(ENTITY, "attention_seq"))
            })
            .collect::<StoreResult<Vec<_>>>()?;
        Ok(into_page(entries, limit, |entry| entry.record.seq))
    }

    pub(crate) async fn list_sessions(
        &self,
        filter: SessionFilter,
        after: Option<SessionPageCursor>,
        limit: PageLimit,
    ) -> StoreResult<Page<SessionIndexEntry, SessionPageCursor>> {
        let mut tx = self.begin_read().await?;
        let project = filter.project.map(ProjectId::into_bytes);
        let project = project.as_ref().map(<[u8; 16]>::as_slice);
        let archived = i64::from(filter.archived == ArchivedFilter::Include);
        let after_at = after.map(|cursor| cursor.last_activity_at.unix_millis());
        let after_id = after.map(|cursor| cursor.session_id.into_bytes());
        let after_id = after_id.as_ref().map(<[u8; 16]>::as_slice);
        let count = fetch_count(limit);
        let rows = select_sessions!(
            "WHERE lifecycle IN ('active', 'archived')
                AND (?1 IS NULL OR project_id = ?1)
                AND (?2 OR lifecycle = 'active')
                AND (?3 IS NULL OR last_activity_at < ?3
                     OR (last_activity_at = ?3 AND session_id > ?4))
             ORDER BY last_activity_at DESC, session_id LIMIT ?5",
            project,
            archived,
            after_at,
            after_id,
            count,
        )
        .fetch_all(&mut *tx)
        .await
        .sql(ENTITY)?;
        let entries = into_entries(rows)?;
        Ok(into_page(entries, limit, |entry| SessionPageCursor {
            last_activity_at: entry.parts().summary.last_activity_at,
            session_id: entry.parts().session_id,
        }))
    }

    pub(crate) async fn scan_sessions(
        &self,
        after: Option<SessionId>,
        limit: PageLimit,
    ) -> StoreResult<Page<SessionIndexEntry, SessionId>> {
        let mut tx = self.begin_read().await?;
        let after = after.map(SessionId::into_bytes);
        let after = after.as_ref().map(<[u8; 16]>::as_slice);
        let count = fetch_count(limit);
        let rows = select_sessions!(
            "WHERE ?1 IS NULL OR session_id > ?1 ORDER BY session_id LIMIT ?2",
            after,
            count,
        )
        .fetch_all(&mut *tx)
        .await
        .sql(ENTITY)?;
        let entries = into_entries(rows)?;
        Ok(into_page(entries, limit, |entry| entry.parts().session_id))
    }

    pub(crate) async fn search_sessions(
        &self,
        search: TitleSearch,
    ) -> StoreResult<Vec<SessionIndexEntry>> {
        let mut tx = self.begin_read().await?;
        let project = search.filter.project.map(ProjectId::into_bytes);
        let project = project.as_ref().map(<[u8; 16]>::as_slice);
        let archived = i64::from(search.filter.archived == ArchivedFilter::Include);
        let pattern = search.query.like_pattern();
        let count = list_count(search.limit);
        let rows = select_sessions!(
            "WHERE lifecycle IN ('active', 'archived')
                AND (?1 IS NULL OR project_id = ?1)
                AND (?2 OR lifecycle = 'active')
                AND title_fold LIKE ?3 ESCAPE '\\'
             ORDER BY last_activity_at DESC, session_id LIMIT ?4",
            project,
            archived,
            pattern,
            count,
        )
        .fetch_all(&mut *tx)
        .await
        .sql(ENTITY)?;
        into_entries(rows)
    }
}

/// Reads rows with `attention_seq > after`, for the attention feed.
pub(crate) async fn attention_after(
    conn: &mut SqliteConnection,
    after: i64,
    count: i64,
) -> StoreResult<Vec<SessionIndexEntry>> {
    let rows = select_sessions!(
        "WHERE attention_seq > ?1 ORDER BY attention_seq LIMIT ?2",
        after,
        count,
    )
    .fetch_all(conn)
    .await
    .sql(ENTITY)?;
    into_entries(rows)
}

/// Reads a row.
pub(crate) async fn load_required(
    conn: &mut SqliteConnection,
    session_id: SessionId,
) -> StoreResult<SessionIndexEntry> {
    let session_id_arg = session_id.as_bytes().as_slice();
    select_sessions!("WHERE session_id = ?1", session_id_arg)
        .fetch_optional(conn)
        .await
        .sql(ENTITY)?
        .ok_or_else(|| not_found(ENTITY))?
        .try_into()
}

/// Reads rows with `change_seq > after`, for the session-list feed.
pub(crate) async fn sessions_after(
    conn: &mut SqliteConnection,
    after: i64,
    count: i64,
) -> StoreResult<Vec<SessionIndexEntry>> {
    let rows = select_sessions!(
        "WHERE change_seq > ?1 ORDER BY change_seq LIMIT ?2",
        after,
        count,
    )
    .fetch_all(conn)
    .await
    .sql(ENTITY)?;
    into_entries(rows)
}

fn into_entries(rows: Vec<SessionRow>) -> StoreResult<Vec<SessionIndexEntry>> {
    rows.into_iter().map(SessionIndexEntry::try_from).collect()
}
