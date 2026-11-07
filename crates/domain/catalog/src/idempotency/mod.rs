//! Master-scope idempotency records (S3-3 §2.2).
use crate::prelude::*;

use std::time::Duration;

use id_base::IdempotencyKey;

use crate::ActorKey;

/// How long a `master_idempotency` row is kept.
pub const IDEMPOTENCY_RETENTION: Duration = Duration::from_secs(30 * 24 * 60 * 60);

text_newtype!(
    /// The name of an idempotent catalog command.
    CommandKind,
    "command_kind",
    1,
    48
);

redacted_bytes!(
    /// The digest of a validated domain command, never covering a secret.
    CommandDigest,
    32
);

/// The stored domain outcome, encoded by the caller. `Debug` prints only its length.
#[derive(Clone, Eq, PartialEq)]
pub struct IdempotencyOutcome(Vec<u8>);

/// The primary key of an idempotency record.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct IdempotencyRef {
    /// Scope.
    pub actor_key: ActorKey,
    /// Client-chosen key.
    pub key: IdempotencyKey,
}

/// The command identity recorded when a command first runs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IdempotencyClaim {
    /// Primary key.
    pub reference: IdempotencyRef,
    /// Command name.
    pub command_kind: CommandKind,
    /// Digest of the validated command.
    pub digest: CommandDigest,
    /// When it first ran.
    pub created_at: Timestamp,
}

/// Records a finished single-transaction command in the same transaction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IdempotentWrite {
    /// Command identity.
    pub claim: IdempotencyClaim,
    /// Outcome replayed to a retry.
    pub outcome: IdempotencyOutcome,
}

/// Finishes a multi-step command's `pending` record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IdempotencyCompletion {
    /// Primary key.
    pub reference: IdempotencyRef,
    /// Outcome replayed to a retry.
    pub outcome: IdempotencyOutcome,
    /// When the command finished.
    pub completed_at: Timestamp,
}

/// Whether a command has finished.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IdempotencyState {
    /// A multi-step command is in flight.
    Pending,
    /// Finished.
    Done {
        /// Outcome replayed to a retry.
        outcome: IdempotencyOutcome,
        /// When it finished.
        completed_at: Timestamp,
    },
}

/// A stored idempotency record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IdempotencyRecord {
    /// Command identity.
    pub claim: IdempotencyClaim,
    /// Progress.
    pub state: IdempotencyState,
}

/// A `pending` record found by startup reconcile.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingIdempotency {
    /// Command identity.
    pub claim: IdempotencyClaim,
    /// The session the command acts on, linking the record to its index row.
    pub session_id: SessionId,
}

/// How reconcile resolves a `pending` record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PendingResolution {
    /// The command finished before the crash.
    Done {
        /// Outcome replayed to a retry.
        outcome: IdempotencyOutcome,
        /// When reconcile finished it.
        completed_at: Timestamp,
    },
    /// The command was rolled back; a retry runs as new.
    Discard,
}

impl IdempotencyOutcome {
    /// Largest accepted encoded size.
    pub const MAX_BYTES: usize = 4096;

    /// Returns the encoded bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for IdempotencyOutcome {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "IdempotencyOutcome({} bytes)", self.0.len())
    }
}

impl TryFrom<Vec<u8>> for IdempotencyOutcome {
    type Error = Error;

    fn try_from(value: Vec<u8>) -> Result<Self, Error> {
        if value.len() <= Self::MAX_BYTES {
            Ok(Self(value))
        } else {
            Err(catalog_err!(
                Invalid {
                    field: "idempotency_result"
                },
                "idempotency outcome is too large"
            ))
        }
    }
}

impl IdempotencyRecord {
    /// Classifies a retry of the command `kind` with `digest`, returning the outcome
    /// to replay.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::IdempotencyConflict`] when the key was used for a different
    /// command, and [`ErrorKind::Busy`] while the original is still `pending`.
    pub fn replay(
        &self,
        kind: &CommandKind,
        digest: &CommandDigest,
    ) -> Result<&IdempotencyOutcome, Error> {
        if self.claim.command_kind != *kind || self.claim.digest != *digest {
            return Err(catalog_err!(
                IdempotencyConflict,
                "idempotency key was used for a different command"
            ));
        }
        match &self.state {
            IdempotencyState::Pending => {
                Err(catalog_err!(Busy, "the original command is still running"))
            }
            IdempotencyState::Done { outcome, .. } => Ok(outcome),
        }
    }
}
