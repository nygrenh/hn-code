//! The frozen header encoding and its validated conversion.
use crate::prelude::*;

use id_base::{EventId, SessionId};
use serde::{Deserialize, Serialize};
use time_base::Timestamp;

use super::{ChainLink, RecordMeta};
use crate::EVENT_FORMAT;

impl EventRecord {
    pub(crate) fn to_wire(&self) -> RecordWire {
        RecordWire {
            format: EVENT_FORMAT,
            session_id: self.link.session_id,
            seq: self.link.seq.get(),
            prev_hash: self.link.prev_hash.map(|hash| HashBytes(hash.into_bytes())),
            event_id: self.meta.event_id,
            occurred_at: self.meta.occurred_at.unix_millis(),
            actor: self.meta.actor,
            kind: self.kind.code(),
            flags: self.flags.bits(),
            body: self.body.clone(),
        }
    }

    pub(crate) fn from_wire(wire: RecordWire) -> Result<Self, Error> {
        if wire.format != EVENT_FORMAT {
            return Err(records_err!(
                UnsupportedFormat {
                    format: wire.format
                },
                format!("unsupported event record format {}", wire.format)
            ));
        }
        let seq = EventSeq::new(wire.seq)?;
        let prev_hash = wire.prev_hash.map(|hash| EventHash::from_bytes(hash.0));
        if seq.is_first() != prev_hash.is_none() {
            return Err(records_err!(
                InvalidHeader { field: "prev_hash" },
                "prev_hash must be absent exactly at seq 1"
            ));
        }
        let occurred_at = Timestamp::from_unix_millis(wire.occurred_at).map_err(|error| {
            records_err!(
                InvalidHeader {
                    field: "occurred_at"
                },
                "event time is out of range",
                error
            )
        })?;
        if wire.kind == 0 {
            return Err(records_err!(
                InvalidHeader { field: "kind" },
                "event kind 0 is reserved"
            ));
        }
        let kind = EventKind::from_code(wire.kind);
        let flags = EventFlags::from_bits(wire.flags);
        KindClass::classify(kind, flags)?;
        Ok(Self {
            link: ChainLink {
                session_id: wire.session_id,
                seq,
                prev_hash,
            },
            meta: RecordMeta {
                event_id: wire.event_id,
                occurred_at,
                actor: wire.actor,
            },
            kind,
            flags,
            body: wire.body,
        })
    }
}

/// The encoded header layout. Field order is the encoding order (frozen).
#[derive(Serialize, Deserialize)]
pub(crate) struct RecordWire {
    pub(crate) format: u8,
    pub(crate) session_id: SessionId,
    pub(crate) seq: u64,
    pub(crate) prev_hash: Option<HashBytes>,
    pub(crate) event_id: EventId,
    pub(crate) occurred_at: i64,
    pub(crate) actor: Actor,
    pub(crate) kind: u16,
    pub(crate) flags: u16,
    #[serde(with = "serde_base::byte_buf")]
    pub(crate) body: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct HashBytes(#[serde(with = "serde_base::fixed_bytes")] pub(crate) [u8; 32]);
