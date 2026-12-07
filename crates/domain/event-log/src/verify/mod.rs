//! Chain verification: genesis, links, claimed copies, unknown-kind policy.
use crate::prelude::*;

use event_records::{EventKind, KindClass};
use id_base::SessionId;

/// What verification does with a record whose kind this build does not know.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UnknownKinds {
    /// Reject it (the master reading its own DB: a newer writer, S3-3 §4.5).
    Reject,
    /// Verify and keep it (clients; projection decides via [`ProjectionGate`]).
    Keep,
}

/// Verifies the first record of `session_id`'s chain.
///
/// # Errors
///
/// Returns [`ErrorKind::SessionMismatch`] for a foreign session,
/// [`ErrorKind::SequenceBreak`] when seq is not 1, [`ErrorKind::InvalidGenesis`]
/// when the kind is not `SessionCreated` and [`ErrorKind::UnknownKind`] under
/// [`UnknownKinds::Reject`]. Pure; no state changes.
pub fn verify_genesis(
    session_id: SessionId,
    record: &EncodedRecord,
    unknown: UnknownKinds,
) -> Result<ChainHead, Error> {
    let header = record.record();
    check_session(session_id, record)?;
    check_seq(EventSeq::FIRST, header.seq())?;
    if header.kind() != EventKind::SESSION_CREATED {
        return Err(event_log_err!(
            InvalidGenesis,
            "the first event must be session-created"
        ));
    }
    check_kind(record, unknown)?;
    Ok(ChainHead::of(record))
}

/// Verifies that `record` directly follows `head`.
///
/// Checks `seq == head.seq + 1`, `prev_hash == head.hash` and the session;
/// the record's own hash is recomputed from its bytes by [`EncodedRecord`].
///
/// # Errors
///
/// Returns [`ErrorKind::SessionMismatch`], [`ErrorKind::SequenceBreak`] (gap
/// or repeat), [`ErrorKind::PrevHashMismatch`], [`ErrorKind::MisplacedGenesis`]
/// for a second `SessionCreated`, [`ErrorKind::UnknownKind`] under
/// [`UnknownKinds::Reject`] and [`ErrorKind::SequenceOverflow`]. Pure.
pub fn verify_next(
    head: &ChainHead,
    record: &EncodedRecord,
    unknown: UnknownKinds,
) -> Result<ChainHead, Error> {
    let header = record.record();
    check_session(head.session_id(), record)?;
    let expected = head
        .seq()
        .next()
        .map_err(|error| event_log_err!(SequenceOverflow, "event sequence overflowed", error))?;
    check_seq(expected, header.seq())?;
    if header.prev_hash() != Some(head.hash()) {
        return Err(event_log_err!(
            PrevHashMismatch {
                seq: header.seq().get()
            },
            "event does not link to the previous event hash"
        ));
    }
    if header.kind() == EventKind::SESSION_CREATED {
        return Err(event_log_err!(
            MisplacedGenesis {
                seq: header.seq().get()
            },
            "session-created may only be the first event"
        ));
    }
    check_kind(record, unknown)?;
    Ok(ChainHead::of(record))
}

/// Checks the redundant `seq` and `hash` copies carried next to `record`
/// (the stored `events.seq`/`hash` columns or a wire event).
///
/// # Errors
///
/// Returns [`ErrorKind::SequenceBreak`] or [`ErrorKind::HashMismatch`] when a
/// copy differs from the decoded or recomputed value.
pub fn verify_claimed(record: &EncodedRecord, seq: EventSeq, hash: EventHash) -> Result<(), Error> {
    check_seq(seq, record.record().seq())?;
    if record.hash() != hash {
        return Err(event_log_err!(
            HashMismatch { seq: seq.get() },
            "event hash does not match its record bytes"
        ));
    }
    Ok(())
}

/// Streaming verifier for one session chain from genesis or a trusted head.
#[derive(Clone, Debug)]
pub struct Verifier {
    session_id: SessionId,
    unknown: UnknownKinds,
    head: Option<ChainHead>,
}

impl Verifier {
    /// Verifies `session_id`'s chain from its first record.
    pub const fn new(session_id: SessionId, unknown: UnknownKinds) -> Self {
        Self {
            session_id,
            unknown,
            head: None,
        }
    }

    /// Continues after `head`, which the caller verified earlier.
    pub const fn resume(head: ChainHead, unknown: UnknownKinds) -> Self {
        Self {
            session_id: head.session_id(),
            unknown,
            head: Some(head),
        }
    }

    /// The last verified head, if any record was verified.
    pub const fn head(&self) -> Option<&ChainHead> {
        self.head.as_ref()
    }

    /// Verifies the next record and advances.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`verify_genesis`] or [`verify_next`]; on error
    /// the verifier is unchanged.
    pub fn push(&mut self, record: &EncodedRecord) -> Result<ChainHead, Error> {
        let head = match &self.head {
            None => verify_genesis(self.session_id, record, self.unknown)?,
            Some(head) => verify_next(head, record, self.unknown)?,
        };
        self.head = Some(head);
        Ok(head)
    }

    /// Strictly decodes stored or received bytes, then verifies them as the
    /// next record.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRecord`] (with the `hn-code-event-records`
    /// error as source) when the bytes do not decode strictly, otherwise the
    /// errors of [`Verifier::push`]. On error the verifier is unchanged.
    pub fn push_bytes(&mut self, bytes: Vec<u8>) -> Result<EncodedRecord, Error> {
        let record = EncodedRecord::decode_strict(bytes)
            .map_err(|error| event_log_err!(InvalidRecord, "event record is invalid", error))?;
        self.push(&record)?;
        Ok(record)
    }
}

fn check_session(session_id: SessionId, record: &EncodedRecord) -> Result<(), Error> {
    let header = record.record();
    if header.session_id() != session_id {
        return Err(event_log_err!(
            SessionMismatch {
                seq: header.seq().get()
            },
            "event belongs to another session"
        ));
    }
    Ok(())
}

fn check_seq(expected: EventSeq, actual: EventSeq) -> Result<(), Error> {
    if expected != actual {
        return Err(event_log_err!(
            SequenceBreak {
                expected: expected.get(),
                actual: actual.get()
            },
            format!("expected event {expected}, found {actual}")
        ));
    }
    Ok(())
}

fn check_kind(record: &EncodedRecord, unknown: UnknownKinds) -> Result<(), Error> {
    let header = record.record();
    if unknown == UnknownKinds::Reject
        && let KindClass::Unknown { .. } = header.kind_class()
    {
        return Err(event_log_err!(
            UnknownKind {
                seq: header.seq().get(),
                kind: header.kind().code()
            },
            "event kind is unknown to this build"
        ));
    }
    Ok(())
}
