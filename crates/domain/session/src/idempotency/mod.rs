//! Session-scope idempotency records (S3-3 §3.3).
use crate::prelude::*;

use std::{fmt, str::FromStr};

use id_base::{ApprovalId, IdempotencyKey, ItemId, MasterId, SummaryChoiceId};
use time_base::Timestamp;
use work_queue::{Actor, AllowMatcher, CommandDigest, CommandDigestBuilder, CommandKind};

use crate::{ApprovalDecision, PlanAnswer, PlanChoice, SummaryWriter};

/// Newest `idempotency` rows kept per session; an older key counts as new.
pub const IDEMPOTENCY_RETENTION: u32 = 4096;
/// Newest `queue_changes` rows kept per session.
pub const QUEUE_CHANGE_RETENTION: u32 = 1024;

/// Largest stored outcome in bytes.
const MAX_OUTCOME_BYTES: usize = 4096;

/// The `actor_key`: a device's id, or the master's for the master itself.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ActorKey([u8; 32]);

impl ActorKey {
    /// Derives the key of `actor` on the master `master`.
    pub fn of(actor: Actor, master: MasterId) -> Self {
        match actor {
            Actor::Master => Self(master.into_bytes()),
            Actor::Device(device) => Self(device.into_bytes()),
        }
    }

    /// Wraps stored bytes.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Borrows the bytes.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// `idempotency.command_kind`: the queue's commands plus the session's own.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CommandKindText {
    /// A queue command.
    Queue(CommandKind),
    /// An approval response.
    RespondApproval,
    /// An answer to a plan.
    DecidePlan,
    /// An answer to the question which model writes a summary.
    ChooseSummaryWriter,
}

impl CommandKindText {
    /// Returns the frozen storage text.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queue(kind) => kind.as_str(),
            Self::RespondApproval => "respond_approval",
            Self::DecidePlan => "decide_plan",
            Self::ChooseSummaryWriter => "choose_summary_writer",
        }
    }
}

impl FromStr for CommandKindText {
    type Err = work_queue::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let own = [
            Self::RespondApproval,
            Self::DecidePlan,
            Self::ChooseSummaryWriter,
        ];
        match own.into_iter().find(|kind| kind.as_str() == text) {
            Some(kind) => Ok(kind),
            None => text.parse().map(Self::Queue),
        }
    }
}

/// The domain outcome a replay returns: at most 4096 opaque bytes.
///
/// The runtime encodes it; this crate keeps it verbatim.
#[derive(Clone, Eq, PartialEq)]
pub struct IdempotencyOutcome(Vec<u8>);

impl IdempotencyOutcome {
    /// Wraps encoded bytes.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidValue`] above 4096 bytes.
    pub fn new(bytes: Vec<u8>) -> Result<Self, Error> {
        if bytes.len() > MAX_OUTCOME_BYTES {
            return Err(session_err!(
                InvalidValue { field: "result" },
                "idempotency outcome is too large"
            ));
        }
        Ok(Self(bytes))
    }

    /// Borrows the bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for IdempotencyOutcome {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "IdempotencyOutcome({} bytes)", self.0.len())
    }
}

/// The primary key of an `idempotency` row.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct IdempotencyRef {
    /// Scope.
    pub actor_key: ActorKey,
    /// Client-chosen key.
    pub key: IdempotencyKey,
}

/// One `idempotency` row, written in the command's own commit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IdempotencyRecord {
    /// Primary key.
    pub reference: IdempotencyRef,
    /// The command kind.
    pub command_kind: CommandKindText,
    /// Digest of the validated command.
    pub digest: CommandDigest,
    /// The item it made or changed.
    pub item_id: Option<ItemId>,
    /// The outcome a replay returns.
    pub outcome: IdempotencyOutcome,
    /// When it ran.
    pub created_at: Timestamp,
}

/// What a repeated key means.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IdempotencyStatus<'a> {
    /// First use, or pruned: run the command.
    New,
    /// The same command ran: return its outcome.
    Replay(&'a IdempotencyOutcome),
}

/// Compares a looked-up record with this command's digest.
///
/// # Errors
///
/// [`ErrorKind::IdempotencyConflict`] when the key was used for another command.
pub fn check_idempotency<'a>(
    existing: Option<&'a IdempotencyRecord>,
    digest: &CommandDigest,
) -> Result<IdempotencyStatus<'a>, Error> {
    match existing {
        None => Ok(IdempotencyStatus::New),
        Some(record) if &record.digest == digest => Ok(IdempotencyStatus::Replay(&record.outcome)),
        Some(_) => Err(session_err!(
            IdempotencyConflict,
            "idempotency key was used for another command"
        )),
    }
}

/// Returns the digest of an approval response.
pub fn approval_digest(approval: ApprovalId, decision: &ApprovalDecision) -> CommandDigest {
    let mut builder = CommandDigestBuilder::new(CommandKindText::RespondApproval.as_str());
    builder.bytes(approval.as_bytes());
    match decision {
        ApprovalDecision::Approve { remember } => {
            builder.text("approve");
            match remember {
                None => {
                    builder.absent();
                }
                Some(spec) => {
                    builder.text(spec.tool.as_str()).text(spec.effect.as_str());
                    match &spec.matcher {
                        AllowMatcher::Any => builder.text("any"),
                        AllowMatcher::ArgvPrefix(pattern) => {
                            builder.text("argv_prefix").text(pattern.as_str())
                        }
                        AllowMatcher::PathGlob(pattern) => {
                            builder.text("path_glob").text(pattern.as_str())
                        }
                    };
                }
            }
        }
        ApprovalDecision::Deny { reason } => {
            builder.text("deny");
            match reason {
                None => builder.absent(),
                Some(reason) => builder.text(reason.as_str()),
            };
        }
    }
    builder.finish()
}

/// Returns the digest of an answer to a plan.
pub fn plan_digest(answer: &PlanAnswer) -> CommandDigest {
    let mut builder = CommandDigestBuilder::new(CommandKindText::DecidePlan.as_str());
    builder
        .bytes(answer.plan.as_bytes())
        .bytes(answer.expected_leaf.as_bytes());
    match &answer.choice {
        PlanChoice::Accept { start, note } => {
            builder.text("accept").text(start.as_str());
            match note {
                None => builder.absent(),
                Some(note) => builder.text(note.as_str()),
            };
        }
        PlanChoice::Reject => {
            builder.text("reject");
        }
    }
    builder.finish()
}

/// Returns the digest of an answer to the question which model writes a summary.
pub fn choice_digest(choice: SummaryChoiceId, writer: SummaryWriter) -> CommandDigest {
    let mut builder = CommandDigestBuilder::new(CommandKindText::ChooseSummaryWriter.as_str());
    builder.bytes(choice.as_bytes()).text(match writer {
        SummaryWriter::Old => "old",
        SummaryWriter::New => "new",
    });
    builder.finish()
}
