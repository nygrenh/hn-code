//! The `events` log: append, paged reads and whole-chain verification.
use crate::prelude::*;

use event_log::{ChainHead, EventHash, UnknownKinds, Verifier};
use event_records::{EncodedRecord, EventSeq};
use session::{EventPage, NewEvent};

use crate::{
    SqliteSessionDb,
    columns::{ActorColumns, blob, bytes_from, int, optional_blob, seq, seq_from},
    error::not_found,
    meta::select_meta,
};

use row::EventRow;

mod row;

const ENTITY: SessionEntity = SessionEntity::Event;
/// Rows fetched at a time, so long logs never sit in memory whole.
const PAGE_ROWS: i64 = 256;

/// Appends one event; its columns come from the record it encodes.
pub(crate) async fn append_event(conn: &mut SqliteConnection, event: &NewEvent) -> StoreResult<()> {
    let record = event.record.record();
    let seq_column = seq(record.seq())?;
    let event_id = blob(&record.event_id());
    let kind = i64::from(record.kind().code());
    let flags = i64::from(record.flags().bits());
    let occurred_at = record.occurred_at().unix_millis();
    let actor = ActorColumns::from(record.actor());
    let turn_id = optional_blob(event.turn_id.as_ref());
    let bytes = event.record.as_bytes();
    let hash = blob(&event.record.hash());
    sqlx::query!(
        "INSERT INTO events
           (seq, event_id, kind, flags, occurred_at, actor_kind, actor_device, turn_id, record, hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        seq_column,
        event_id,
        kind,
        flags,
        occurred_at,
        actor.kind,
        actor.device,
        turn_id,
        bytes,
        hash,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

/// Returns the last event's sequence and hash.
pub(crate) async fn last_event(
    conn: &mut SqliteConnection,
) -> StoreResult<Option<(EventSeq, EventHash)>> {
    let row = sqlx::query!("SELECT seq, hash FROM events ORDER BY seq DESC LIMIT 1")
        .fetch_optional(&mut *conn)
        .await
        .sql(ENTITY)?;
    row.map(|row| {
        Ok((
            seq_from(row.seq, ENTITY, "seq")?,
            bytes_from(&row.hash, ENTITY, "hash")?,
        ))
    })
    .transpose()
}

/// Fetches and validates up to one page from `from`.
pub(crate) async fn event_page(
    conn: &mut SqliteConnection,
    from: i64,
) -> StoreResult<Vec<EncodedRecord>> {
    let rows = sqlx::query_as!(
        EventRow,
        "SELECT seq, event_id, kind, flags, occurred_at, actor_kind, actor_device, turn_id, record, hash
         FROM events WHERE seq >= ?1 ORDER BY seq LIMIT ?2",
        from,
        PAGE_ROWS,
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    rows.into_iter().map(EncodedRecord::try_from).collect()
}

impl SqliteSessionDb {
    pub(crate) async fn verify_log(&self) -> StoreResult<ChainHead> {
        let mut tx = self.begin_read().await?;
        let meta = select_meta(&mut tx).await?;
        let mut verifier = Verifier::new(meta.session_id, UnknownKinds::Reject);
        let mut from = 1;
        loop {
            let page = event_page(&mut tx, from).await?;
            let Some(last) = page.last() else {
                break;
            };
            from = seq(last.record().seq())?.saturating_add(1);
            for record in &page {
                verifier.push(record).stored(ENTITY, "chain")?;
            }
        }
        verifier.head().copied().ok_or_else(|| not_found(ENTITY))
    }

    pub(crate) async fn read_log(
        &self,
        from_seq: EventSeq,
        max_bytes: u32,
    ) -> StoreResult<EventPage> {
        let mut tx = self.begin_read().await?;
        let budget = u64::from(max_bytes);
        let mut used = 0_u64;
        let mut from = seq(from_seq)?;
        let mut records = Vec::new();
        loop {
            let page = event_page(&mut tx, from).await?;
            let Some(last) = page.last() else {
                return Ok(EventPage {
                    records,
                    next: None,
                });
            };
            from = seq(last.record().seq())?.saturating_add(1);
            for record in page {
                let len = int(record.as_bytes().len() as u64, "record")?.unsigned_abs();
                if !records.is_empty() && used.saturating_add(len) > budget {
                    return Ok(EventPage {
                        next: Some(record.record().seq()),
                        records,
                    });
                }
                used = used.saturating_add(len);
                records.push(record);
            }
        }
    }
}
