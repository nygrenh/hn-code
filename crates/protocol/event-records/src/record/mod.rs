//! The `EventRecord` header plus opaque body (S3-3 §4.1).
use crate::prelude::*;

use id_base::{EventId, SessionId};
use time_base::Timestamp;

use crate::kind::Criticality;

pub(crate) use wire::RecordWire;

/// A record's position in its session chain. `prev_hash` is absent exactly at seq 1.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ChainLink {
    session_id: SessionId,
    seq: EventSeq,
    prev_hash: Option<EventHash>,
}

impl ChainLink {
    /// The first position of `session_id`'s chain.
    pub const fn genesis(session_id: SessionId) -> Self {
        Self {
            session_id,
            seq: EventSeq::FIRST,
            prev_hash: None,
        }
    }

    /// The position after the record at `prev_seq` whose hash is `prev_hash`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::SequenceOverflow`] when `prev_seq` is `u64::MAX`.
    pub fn after(
        session_id: SessionId,
        prev_seq: EventSeq,
        prev_hash: EventHash,
    ) -> Result<Self, Error> {
        Ok(Self {
            session_id,
            seq: prev_seq.next()?,
            prev_hash: Some(prev_hash),
        })
    }

    /// The owning session.
    pub const fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// The record's sequence number.
    pub const fn seq(&self) -> EventSeq {
        self.seq
    }

    /// The previous record's hash; `None` only at seq 1.
    pub const fn prev_hash(&self) -> Option<EventHash> {
        self.prev_hash
    }
}

/// Header fields that carry no chain invariant.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RecordMeta {
    /// Unique id of the event.
    pub event_id: EventId,
    /// When the event happened (UTC).
    pub occurred_at: Timestamp,
    /// Who caused the event.
    pub actor: Actor,
}

/// A decoded or newly built event record: header plus canonical body bytes.
///
/// Every value satisfies the header rules: seq >= 1, `prev_hash` absent
/// exactly at seq 1, kind non-zero and, for a known kind, flags that match
/// the registry. The body is opaque here; [`EventRecord::decode_body`]
/// interprets it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventRecord {
    link: ChainLink,
    meta: RecordMeta,
    kind: EventKind,
    flags: EventFlags,
    body: Vec<u8>,
}

impl EventRecord {
    /// Builds a record from a registered body, validating it for writing.
    ///
    /// Kind and flags come from the registry. Size is checked by
    /// [`EncodedRecord::encode`].
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::UnregisteredKind`] for [`EventBody::Unknown`],
    /// [`ErrorKind::UnregisteredCode`] or [`ErrorKind::UnregisteredExt`] for
    /// values a writer must not write, [`ErrorKind::InvalidField`] for a field
    /// rule violation, and [`ErrorKind::Encode`] when encoding fails.
    pub fn new(link: ChainLink, meta: RecordMeta, body: &EventBody) -> Result<Self, Error> {
        let (kind, body) = body.encode_for_write()?;
        let criticality = kind
            .info()
            .map_or(Criticality::Critical, |info| info.criticality());
        Ok(Self {
            link,
            meta,
            kind,
            flags: EventFlags::for_criticality(criticality),
            body,
        })
    }

    /// Builds a record of a reserved test kind with arbitrary flags and body.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::UnregisteredKind`] when `kind` is outside
    /// [`EventKind::TEST_RANGE`].
    #[cfg(any(test, feature = "test-kinds"))]
    pub fn new_test_kind(
        link: ChainLink,
        meta: RecordMeta,
        kind: EventKind,
        flags: EventFlags,
        body: Vec<u8>,
    ) -> Result<Self, Error> {
        if !kind.is_test_range() {
            return Err(records_err!(
                UnregisteredKind { kind: kind.code() },
                "test records must use the reserved test kind range"
            ));
        }
        Ok(Self {
            link,
            meta,
            kind,
            flags,
            body,
        })
    }

    /// The chain position.
    pub const fn link(&self) -> &ChainLink {
        &self.link
    }

    /// Header fields without chain invariants.
    pub const fn meta(&self) -> &RecordMeta {
        &self.meta
    }

    /// The owning session.
    pub const fn session_id(&self) -> SessionId {
        self.link.session_id
    }

    /// The sequence number.
    pub const fn seq(&self) -> EventSeq {
        self.link.seq
    }

    /// The previous record's hash; `None` only at seq 1.
    pub const fn prev_hash(&self) -> Option<EventHash> {
        self.link.prev_hash
    }

    /// The event id.
    pub const fn event_id(&self) -> EventId {
        self.meta.event_id
    }

    /// When the event happened.
    pub const fn occurred_at(&self) -> Timestamp {
        self.meta.occurred_at
    }

    /// The attributed actor.
    pub const fn actor(&self) -> Actor {
        self.meta.actor
    }

    /// The kind number.
    pub const fn kind(&self) -> EventKind {
        self.kind
    }

    /// The header flags as stored.
    pub const fn flags(&self) -> EventFlags {
        self.flags
    }

    /// The canonical body bytes.
    pub fn body_bytes(&self) -> &[u8] {
        &self.body
    }

    /// How a reader must treat this record's kind.
    pub fn kind_class(&self) -> KindClass {
        // Validated at construction, so classification cannot fail here.
        KindClass::classify(self.kind, self.flags).unwrap_or(KindClass::Unknown {
            criticality: Criticality::Critical,
        })
    }

    /// Strictly decodes the body (rule E11) and checks its field bounds.
    ///
    /// Unknown kinds decode to [`EventBody::Unknown`] with the bytes kept.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Decode`], [`ErrorKind::TrailingBytes`] or
    /// [`ErrorKind::NonCanonical`] for malformed body bytes (including bad
    /// UTF-8, a bool byte other than 0 or 1, an over-bound field or unsorted
    /// ext tags) and [`ErrorKind::InvalidField`] for a field rule violation.
    pub fn decode_body(&self) -> Result<EventBody, Error> {
        EventBody::decode(self.kind_class(), self.kind, self.flags, &self.body)
    }
}

pub(crate) mod wire;
