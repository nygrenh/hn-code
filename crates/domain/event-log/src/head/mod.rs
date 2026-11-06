//! The verified tip of a session chain.
use crate::prelude::*;

use event_records::ChainLink;
use id_base::SessionId;

/// The last verified record of a chain: its session, sequence and hash.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ChainHead {
    session_id: SessionId,
    seq: EventSeq,
    hash: EventHash,
}

impl ChainHead {
    /// Rebuilds a head from trusted stored values, for example after a
    /// previous verification was persisted.
    pub const fn from_trusted(session_id: SessionId, seq: EventSeq, hash: EventHash) -> Self {
        Self {
            session_id,
            seq,
            hash,
        }
    }

    /// The head of a chain whose last verified record is `record`.
    pub(crate) fn of(record: &EncodedRecord) -> Self {
        Self {
            session_id: record.record().session_id(),
            seq: record.record().seq(),
            hash: record.hash(),
        }
    }

    /// The chain's session.
    pub const fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// The last verified sequence number.
    pub const fn seq(&self) -> EventSeq {
        self.seq
    }

    /// The last verified record hash.
    pub const fn hash(&self) -> EventHash {
        self.hash
    }

    /// The chain position a writer uses for the next record.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::SequenceOverflow`] when the head is at `u64::MAX`.
    pub fn next_link(&self) -> Result<ChainLink, Error> {
        ChainLink::after(self.session_id, self.seq, self.hash)
            .map_err(|error| event_log_err!(SequenceOverflow, "event sequence overflowed", error))
    }
}
