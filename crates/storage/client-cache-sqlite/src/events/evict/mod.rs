//! Whole-session LRU eviction over the session-count and byte limits.
use crate::prelude::*;

use id_base::{MasterId, SessionId};

use super::drop_sessions;
use crate::columns::{master_from, session_from};
use crate::store::CacheLimits;

/// Evicts least recently used sessions over the limits, never `keep`.
pub(super) async fn evict(
    conn: &mut SqliteConnection,
    master: MasterId,
    keep: SessionId,
    limits: CacheLimits,
) -> Result<(), Error> {
    let master_id = master.into_bytes().to_vec();
    let keep_id = keep.into_bytes().to_vec();
    let max_sessions = i64::from(limits.max_sessions_per_master());
    // A limit beyond SQLite's integer range is no limit.
    let max_bytes = i64::try_from(limits.max_bytes()).unwrap_or(i64::MAX);
    loop {
        let count = sqlx::query_scalar!(
            r#"SELECT COUNT(*) AS "count!: i64" FROM cached_sessions WHERE master_id = ?1"#,
            master_id
        )
        .fetch_one(&mut *conn)
        .await
        .sql()?;
        if count <= max_sessions {
            break;
        }
        let victim = sqlx::query_scalar!(
            r#"SELECT session_id AS "session_id!" FROM cached_sessions
               WHERE master_id = ?1 AND session_id != ?2
               ORDER BY last_access_at, session_id LIMIT 1"#,
            master_id,
            keep_id,
        )
        .fetch_optional(&mut *conn)
        .await
        .sql()?;
        let Some(victim) = victim else { break };
        drop_sessions(conn, master, &[session_from(&victim)?]).await?;
    }
    loop {
        let total = sqlx::query_scalar!(
            r#"SELECT COALESCE(SUM(bytes), 0) AS "total!: i64" FROM cached_sessions"#
        )
        .fetch_one(&mut *conn)
        .await
        .sql()?;
        if total <= max_bytes {
            break;
        }
        let victim = sqlx::query!(
            r#"SELECT master_id AS "master_id!", session_id AS "session_id!" FROM cached_sessions
               WHERE NOT (master_id = ?1 AND session_id = ?2)
               ORDER BY last_access_at, master_id, session_id LIMIT 1"#,
            master_id,
            keep_id,
        )
        .fetch_optional(&mut *conn)
        .await
        .sql()?;
        let Some(victim) = victim else { break };
        let owner = master_from(&victim.master_id)?;
        drop_sessions(conn, owner, &[session_from(&victim.session_id)?]).await?;
    }
    Ok(())
}
