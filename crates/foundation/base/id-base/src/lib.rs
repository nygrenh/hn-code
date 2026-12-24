//! hn-code identifier newtypes.
//!
//! Every semantic identifier has its own type. UUID ids (`SessionId`,
//! `ItemId`, ..., `IdempotencyKey`) are 16 bytes; [`MasterId`] and
//! [`DeviceId`] are 32-byte SHA-256 fingerprints of a Noise static public key
//! under distinct domain tags (S3-1 §7.2). [`ServerAddress`] names a model server.
//!
//! Serde exception (AGENTS.md A-6, decision O-4): these passive value types
//! implement Serde and are used directly in wire DTOs and event records. In
//! binary formats (postcard) a UUID id is 16 raw bytes and a fingerprint 32
//! raw bytes; in human-readable formats (JSON) a UUID id is its lowercase
//! hyphenated text and a fingerprint 64 lowercase hex digits. A server address is
//! text in both. No other domain type gains Serde.
//!
//! ```
//! use hn_code_id_base::{MasterId, SessionId};
//!
//! # fn main() -> Result<(), hn_code_id_base::Error> {
//! let session = SessionId::random()?;
//! assert_eq!(session.to_string().parse::<SessionId>()?, session);
//!
//! let master = MasterId::from_static_pub(&[0; 32]);
//! assert_eq!(master.to_string().len(), 64);
//! # Ok(())
//! # }
//! ```
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    id_err {
        InvalidLength { expected: usize, actual: usize },
        InvalidFormat,
        Entropy
    }
);

pub use address::ServerAddress;
pub use fingerprint::{DeviceId, MasterId, STATIC_PUB_LEN};
pub use ids::{
    ApprovalId, AttemptId, BlockId, ContextRootId, EventId, IdempotencyKey, InviteId, ItemId,
    MessageId, PlanId, ProfileId, ProjectId, RuleId, SessionId, SummaryChoiceId, SummaryId,
    ToolCallId, TurnId, UploadId,
};

// Declared first so `uuid_id!` is in textual scope for `ids`.
#[macro_use]
mod uuid_id;

mod address;
mod fingerprint;
mod ids;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
