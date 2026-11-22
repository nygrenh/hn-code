//! Cached session chains: verified on write, re-verified on load, evicted LRU.
use crate::prelude::*;

use client_state::CachedRecord;
use event_log::{ChainHead, EncodedRecord, EventHash, EventSeq, UnknownKinds, Verifier};
use event_records::MAX_EVENT_BYTES;
use id_base::{MasterId, SessionId};

use crate::columns::{array_from, bounded, int, session_from, u64_from};
use crate::error::conflict;
use crate::registry::require_active;
use crate::store::CacheLimits;

use evict::evict;

mod evict;

struct HeadRow {
    session_id: Vec<u8>,
    head_seq: i64,
    head_hash: Vec<u8>,
}

struct EventRow {
    seq: i64,
    record: Vec<u8>,
    hash: Vec<u8>,
}

/// A cached session as read, before re-verification.
pub(crate) struct StoredSession {
    pub(crate) session: SessionId,
    head: ChainHead,
    rows: Vec<EventRow>,
}

/// A verified record about to be stored.
struct Fresh {
    seq: i64,
    bytes: Vec<u8>,
    hash: Vec<u8>,
}

/// Appends records that continue the cached chain of `session`.
///
/// Records the cache already holds are skipped when their hash matches, so two
/// writers may store the same chain. Fails with `Conflict` when a record differs
/// from the cached one or does not link to the cached head.
pub(crate) async fn append(
    conn: &mut SqliteConnection,
    master: MasterId,
    session: SessionId,
    records: &[CachedRecord],
    limits: CacheLimits,
    now: Timestamp,
) -> Result<(), Error> {
    if records.is_empty() {
        return Ok(());
    }
    require_active(conn, master).await?;
    let master_id = master.into_bytes().to_vec();
    let session_id = session.into_bytes().to_vec();
    let head = sqlx::query_as!(
        HeadRow,
        r#"SELECT session_id AS "session_id!", head_seq, head_hash FROM cached_sessions
           WHERE master_id = ?1 AND session_id = ?2"#,
        master_id,
        session_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .sql()?
    .map(|row| stored_head(&row))
    .transpose()?;
    let mut verifier = head.map_or_else(
        || Verifier::new(session, UnknownKinds::Keep),
        |head| Verifier::resume(head, UnknownKinds::Keep),
    );
    let mut fresh = Vec::new();
    for record in records {
        bounded(record.bytes.len(), MAX_EVENT_BYTES, "record")?;
        if head.is_some_and(|head| record.seq <= head.seq().get()) {
            check_cached(conn, &master_id, &session_id, record).await?;
            continue;
        }
        let encoded = EncodedRecord::decode_strict(record.bytes.clone()).map_err(|error| {
            client_cache_err!(Invalid { field: "record" }, "record does not decode", error)
        })?;
        let seq = EventSeq::new(record.seq).map_err(|error| {
            client_cache_err!(Invalid { field: "seq" }, "record seq is invalid", error)
        })?;
        event_log::verify_claimed(&encoded, seq, record.hash).map_err(|error| {
            client_cache_err!(
                Invalid { field: "hash" },
                "record seq or hash does not match its bytes",
                error
            )
        })?;
        verifier.push(&encoded).map_err(|error| {
            client_cache_err!(Conflict, "records do not continue the cached chain", error)
        })?;
        fresh.push(Fresh {
            seq: int(record.seq, "seq")?,
            bytes: record.bytes.clone(),
            hash: record.hash.as_bytes().to_vec(),
        });
    }
    let Some(new_head) = verifier.head().copied().filter(|_| !fresh.is_empty()) else {
        return Ok(());
    };
    let added = fresh.iter().map(|record| record.bytes.len()).sum::<usize>();
    let added = i64::try_from(added).map_err(|error| {
        client_cache_err!(Invalid { field: "records" }, "records are too large", error)
    })?;
    let head_seq = int(new_head.seq().get(), "seq")?;
    let head_hash = new_head.hash().as_bytes().to_vec();
    let now = now.unix_millis();
    sqlx::query!(
        "INSERT INTO cached_sessions (master_id, session_id, head_seq, head_hash, bytes,
            last_access_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (master_id, session_id) DO UPDATE SET
            head_seq = excluded.head_seq, head_hash = excluded.head_hash,
            bytes = cached_sessions.bytes + excluded.bytes,
            last_access_at = excluded.last_access_at",
        master_id,
        session_id,
        head_seq,
        head_hash,
        added,
        now,
    )
    .execute(&mut *conn)
    .await
    .sql()?;
    for record in fresh {
        sqlx::query!(
            "INSERT INTO events (master_id, session_id, seq, record, hash)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            master_id,
            session_id,
            record.seq,
            record.bytes,
            record.hash,
        )
        .execute(&mut *conn)
        .await
        .sql()?;
    }
    evict(conn, master, session, limits).await
}

/// Reads the master's cached sessions, or the one named, without verifying them.
pub(crate) async fn read(
    conn: &mut SqliteConnection,
    master: MasterId,
    only: Option<SessionId>,
) -> Result<Vec<StoredSession>, Error> {
    let master_id = master.into_bytes().to_vec();
    let only = only.map(|session| session.into_bytes().to_vec());
    let heads = sqlx::query_as!(
        HeadRow,
        r#"SELECT session_id AS "session_id!", head_seq, head_hash FROM cached_sessions
           WHERE master_id = ?1 AND (?2 IS NULL OR session_id = ?2) ORDER BY session_id"#,
        master_id,
        only,
    )
    .fetch_all(&mut *conn)
    .await
    .sql()?;
    let mut sessions = Vec::with_capacity(heads.len());
    for row in heads {
        let rows = sqlx::query_as!(
            EventRow,
            "SELECT seq, record, hash FROM events WHERE master_id = ?1 AND session_id = ?2
             ORDER BY seq",
            master_id,
            row.session_id,
        )
        .fetch_all(&mut *conn)
        .await
        .sql()?;
        sessions.push(StoredSession {
            session: session_from(&row.session_id)?,
            head: stored_head(&row)?,
            rows,
        });
    }
    Ok(sessions)
}

impl StoredSession {
    /// Re-verifies the whole chain against its stored columns and head; `None`
    /// when anything was tampered with.
    pub(crate) fn verify(self) -> Option<Vec<CachedRecord>> {
        let mut verifier = Verifier::new(self.session, UnknownKinds::Keep);
        let mut records = Vec::with_capacity(self.rows.len());
        for row in self.rows {
            let seq = u64::try_from(row.seq).ok()?;
            let hash = EventHash::from_bytes(<[u8; 32]>::try_from(row.hash.as_slice()).ok()?);
            let encoded = EncodedRecord::decode_strict(row.record).ok()?;
            event_log::verify_claimed(&encoded, EventSeq::new(seq).ok()?, hash).ok()?;
            verifier.push(&encoded).ok()?;
            records.push(CachedRecord {
                seq,
                hash,
                bytes: encoded.into_bytes(),
            });
        }
        (verifier.head() == Some(&self.head)).then_some(records)
    }
}

/// Deletes cached sessions (events cascade).
pub(crate) async fn drop_sessions(
    conn: &mut SqliteConnection,
    master: MasterId,
    sessions: &[SessionId],
) -> Result<(), Error> {
    let master_id = master.into_bytes().to_vec();
    for session in sessions {
        let session_id = session.into_bytes().to_vec();
        sqlx::query!(
            "DELETE FROM cached_sessions WHERE master_id = ?1 AND session_id = ?2",
            master_id,
            session_id,
        )
        .execute(&mut *conn)
        .await
        .sql()?;
    }
    Ok(())
}

/// Marks sessions as used now, for eviction order.
pub(crate) async fn touch(
    conn: &mut SqliteConnection,
    master: MasterId,
    sessions: &[SessionId],
    now: Timestamp,
) -> Result<(), Error> {
    let master_id = master.into_bytes().to_vec();
    let now = now.unix_millis();
    for session in sessions {
        let session_id = session.into_bytes().to_vec();
        sqlx::query!(
            "UPDATE cached_sessions SET last_access_at = MAX(last_access_at, ?1)
             WHERE master_id = ?2 AND session_id = ?3",
            now,
            master_id,
            session_id,
        )
        .execute(&mut *conn)
        .await
        .sql()?;
    }
    Ok(())
}

/// Checks a record the cache already holds against the stored hash.
async fn check_cached(
    conn: &mut SqliteConnection,
    master_id: &[u8],
    session_id: &[u8],
    record: &CachedRecord,
) -> Result<(), Error> {
    let seq = int(record.seq, "seq")?;
    let stored = sqlx::query_scalar!(
        "SELECT hash FROM events WHERE master_id = ?1 AND session_id = ?2 AND seq = ?3",
        master_id,
        session_id,
        seq,
    )
    .fetch_optional(&mut *conn)
    .await
    .sql()?;
    if stored.as_deref() == Some(record.hash.as_bytes().as_slice()) {
        Ok(())
    } else {
        Err(conflict("record differs from the cached chain"))
    }
}

fn stored_head(row: &HeadRow) -> Result<ChainHead, Error> {
    let session = session_from(&row.session_id)?;
    let seq = EventSeq::new(u64_from(row.head_seq, "head_seq")?).stored("head_seq")?;
    let hash = EventHash::from_bytes(array_from(&row.head_hash, "head_hash")?);
    Ok(ChainHead::from_trusted(session, seq, hash))
}
