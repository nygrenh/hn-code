#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use id_base::Id;
use protocol::{Cursor, WireEvent};

error_base::define_error!(
    Error,
    ErrorKind {
        WrongSession,
        OutOfOrder,
        PreviousHashMismatch,
        ConflictingDuplicate
    }
);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IngestDecision {
    Applied,
    Duplicate,
}

#[derive(Clone, Debug)]
pub struct SyncState {
    session_id: Id,
    cursor: Cursor,
    hashes: BTreeMap<u64, [u8; 32]>,
}

impl SyncState {
    pub fn new(session_id: Id) -> Self {
        Self {
            session_id,
            cursor: Cursor::beginning(),
            hashes: BTreeMap::new(),
        }
    }

    pub fn from_history(
        session_id: Id,
        history: impl IntoIterator<Item = (u64, [u8; 32])>,
    ) -> Result<Self, Error> {
        let mut state = Self::new(session_id);
        for (sequence, hash) in history {
            if sequence != state.cursor.next_sequence {
                return Err(Error::new(
                    ErrorKind::OutOfOrder,
                    "replica history is not contiguous",
                ));
            }
            state.hashes.insert(sequence, hash);
            state.cursor = Cursor {
                next_sequence: sequence + 1,
                last_hash: Some(hash),
            };
        }
        Ok(state)
    }

    pub fn session_id(&self) -> Id {
        self.session_id
    }

    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    pub fn ingest(&mut self, event: &WireEvent) -> Result<IngestDecision, Error> {
        if event.session_id != self.session_id {
            return Err(Error::new(
                ErrorKind::WrongSession,
                "event belongs to another session",
            ));
        }

        if event.sequence < self.cursor.next_sequence {
            return match self.hashes.get(&event.sequence) {
                Some(hash) if hash == &event.hash => Ok(IngestDecision::Duplicate),
                _ => Err(Error::new(
                    ErrorKind::ConflictingDuplicate,
                    "received a conflicting event for an already applied sequence",
                )),
            };
        }
        if event.sequence > self.cursor.next_sequence {
            return Err(Error::new(
                ErrorKind::OutOfOrder,
                "received an event with a sequence gap",
            ));
        }
        if event.previous_hash != self.cursor.last_hash {
            return Err(Error::new(
                ErrorKind::PreviousHashMismatch,
                "event does not continue the local cursor",
            ));
        }

        self.hashes.insert(event.sequence, event.hash);
        self.cursor = Cursor {
            next_sequence: event.sequence + 1,
            last_hash: Some(event.hash),
        };
        Ok(IngestDecision::Applied)
    }

    pub fn resume(&self, request_id: Id) -> protocol::ResumeRequest {
        protocol::ResumeRequest {
            request_id,
            session_id: self.session_id,
            cursor: self.cursor,
        }
    }
}

pub mod prelude {
    pub use crate::{Error, ErrorKind, IngestDecision, SyncState};
}

pub mod re_exports {
    pub use protocol::{Cursor, WireEvent};
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{WireEventPayload, WireTimestamp};

    fn event(
        session_id: Id,
        sequence: u64,
        previous_hash: Option<[u8; 32]>,
        hash: [u8; 32],
    ) -> WireEvent {
        WireEvent {
            session_id,
            sequence,
            event_id: Id::new_v4(),
            occurred_at: WireTimestamp {
                seconds: sequence as i64,
                nanoseconds: 0,
            },
            previous_hash,
            hash,
            payload: if sequence == 1 {
                WireEventPayload::SessionStarted
            } else {
                WireEventPayload::Message {
                    content: format!("{sequence}"),
                }
            },
        }
    }

    #[test]
    fn resumes_in_order_and_replays_idempotently() {
        let session_id = Id::new_v4();
        let first = event(session_id, 1, None, [1; 32]);
        let second = event(session_id, 2, Some([1; 32]), [2; 32]);
        let mut state = SyncState::new(session_id);
        assert_eq!(state.ingest(&first).unwrap(), IngestDecision::Applied);
        assert_eq!(state.ingest(&first).unwrap(), IngestDecision::Duplicate);
        assert_eq!(state.ingest(&second).unwrap(), IngestDecision::Applied);
        assert_eq!(state.cursor().next_sequence, 3);
    }

    #[test]
    fn rejects_sequence_gaps() {
        let session_id = Id::new_v4();
        let mut state = SyncState::new(session_id);
        let error = state
            .ingest(&event(session_id, 2, None, [2; 32]))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::OutOfOrder);
    }
}
