//! Hash-chain verification over opaque event records (S3-3 §4.1, §10).
//!
//! A session's events form one linear chain: record `n + 1` carries
//! `seq = n + 1`, the same `session_id` and `prev_hash` = the hash of record
//! `n`; record 1 is `SessionCreated` with no `prev_hash`. Each hash is
//! [`EventHash::of_record`] over the exact stored bytes, which
//! [`EncodedRecord`] computes. Bodies stay opaque here: `hn-code-session` and the
//! client projection validate body semantics.
//!
//! [`verify_genesis`] and [`verify_next`] check one record against the chain
//! head and return the new head; [`Verifier`] streams a whole chain;
//! [`verify_claimed`] checks the redundant `seq`/`hash` copies a store or the
//! wire carries. [`ProjectionGate`] applies the unknown-kind rules of S3-3
//! §4.5 for readers that project.
//!
//! ```
//! use hn_code_event_log::{UnknownKinds, Verifier};
//! use event_records::{
//!     Actor, ChainLink, EncodedRecord, EventRecord, ExtList, Mode, RecordMeta, SessionCreated,
//!     re_exports::{EventId, MasterId, ProjectId, SessionId, Timestamp},
//! };
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let session = SessionId::from_bytes([1; 16]);
//! let body = SessionCreated {
//!     master_id: MasterId::from_bytes([2; 32]),
//!     project_id: ProjectId::from_bytes([3; 16]),
//!     mode: Mode::Ask,
//!     default_profile_id: None,
//!     ext: ExtList::empty(),
//! };
//! let meta = RecordMeta {
//!     event_id: EventId::from_bytes([4; 16]),
//!     occurred_at: Timestamp::UNIX_EPOCH,
//!     actor: Actor::Master,
//! };
//! let record = EventRecord::new(ChainLink::genesis(session), meta, &body.into())?;
//! let genesis = EncodedRecord::encode(record)?;
//!
//! let mut verifier = Verifier::new(session, UnknownKinds::Reject);
//! let head = verifier.push(&genesis)?;
//! assert_eq!(head.hash(), genesis.hash());
//! # Ok(())
//! # }
//! ```
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    event_log_err {
        InvalidRecord,
        SessionMismatch { seq: u64 },
        SequenceBreak { expected: u64, actual: u64 },
        PrevHashMismatch { seq: u64 },
        HashMismatch { seq: u64 },
        InvalidGenesis,
        MisplacedGenesis { seq: u64 },
        UnknownKind { seq: u64, kind: u16 },
        SequenceOverflow
    }
);

pub use event_records::{EncodedRecord, EventHash, EventSeq};
pub use gate::{Admission, ProjectionGate};
pub use head::ChainHead;
pub use verify::{UnknownKinds, Verifier, verify_claimed, verify_genesis, verify_next};

mod gate;
mod head;
mod verify;

pub mod prelude;
pub mod re_exports;
