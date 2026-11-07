//! The `events` row: extracted columns are a redundant index over `record`.
use crate::prelude::*;

use event_records::{self as records, EncodedRecord, EventRecord, KindClass};
use id_base::TurnId;
use session::SessionEvent;

use crate::{
    columns::{ActorColumns, actor_from, blob, optional_blob},
    error::corrupt,
};

const ENTITY: SessionEntity = SessionEntity::Event;

pub(super) struct EventRow {
    pub(super) seq: i64,
    pub(super) event_id: Vec<u8>,
    pub(super) kind: i64,
    pub(super) flags: i64,
    pub(super) occurred_at: i64,
    pub(super) actor_kind: String,
    pub(super) actor_device: Option<Vec<u8>>,
    pub(super) turn_id: Option<Vec<u8>>,
    pub(super) record: Vec<u8>,
    pub(super) hash: Vec<u8>,
}

impl TryFrom<EventRow> for EncodedRecord {
    type Error = session::Error;

    /// Decodes `record` strictly and compares every extracted column with it.
    fn try_from(row: EventRow) -> StoreResult<Self> {
        let encoded = Self::decode_strict(row.record).stored(ENTITY, "record")?;
        let record = encoded.record();
        let matches = |holds: bool, detail| {
            if holds {
                Ok(())
            } else {
                Err(corrupt(ENTITY, detail))
            }
        };
        matches(
            u64::try_from(row.seq).ok() == Some(record.seq().get()),
            "seq",
        )?;
        matches(row.event_id == blob(&record.event_id()), "event_id")?;
        matches(row.kind == i64::from(record.kind().code()), "kind")?;
        matches(row.flags == i64::from(record.flags().bits()), "flags")?;
        matches(
            row.occurred_at == record.occurred_at().unix_millis(),
            "occurred_at",
        )?;
        let actor = ActorColumns::from(record.actor());
        let stored = actor_from(
            &row.actor_kind,
            row.actor_device.as_deref(),
            ENTITY,
            "actor",
        )?;
        matches(ActorColumns::from(stored).device == actor.device, "actor")?;
        matches(row.hash == blob(&encoded.hash()), "hash")?;
        let turn = record_turn(record)?;
        matches(row.turn_id == optional_blob(turn.as_ref()), "turn_id")?;
        Ok(encoded)
    }
}

/// Decodes the body strictly; a known kind that fails is corrupt, an unknown one has no turn.
fn record_turn(record: &EventRecord) -> StoreResult<Option<TurnId>> {
    match record.kind_class() {
        KindClass::Unknown { .. } => Ok(None),
        KindClass::Known(_) => {
            let body: records::EventBody = record.decode_body().stored(ENTITY, "body")?;
            let event = SessionEvent::try_from(body).stored(ENTITY, "body")?;
            Ok(event.turn_id())
        }
    }
}
