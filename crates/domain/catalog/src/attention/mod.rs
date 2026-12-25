//! Durable per-session attention (S3-3 §2.3, §8.6; S4 R-08).
use crate::prelude::*;

use id_base::{ApprovalId, PlanId, SummaryChoiceId, TurnId};

/// What needs a client's attention.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AttentionState {
    /// Nothing is left; the transition exists to announce a resolved approval, choice or plan.
    None,
    /// An approval is pending.
    AwaitingApproval {
        /// The pending approval.
        approval_id: ApprovalId,
        /// The turn asking, when the approval belongs to a turn.
        turn_id: Option<TurnId>,
    },
    /// A summary waits until somebody chooses the model that writes it.
    AwaitingChoice {
        /// The open question.
        choice_id: SummaryChoiceId,
    },
    /// A plan waits for a decision.
    PlanReady {
        /// The plan.
        plan_id: PlanId,
        /// The latest turn that ended while it waited.
        turn_id: Option<TurnId>,
    },
    /// A turn completed.
    TurnFinished {
        /// The finished turn.
        turn_id: TurnId,
    },
    /// A turn failed.
    TurnFailed {
        /// The failed turn.
        turn_id: TurnId,
    },
    /// Work was interrupted.
    Interrupted {
        /// The interrupted turn, when the item was a turn.
        turn_id: Option<TurnId>,
    },
}

/// How an approval ended.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ApprovalOutcome {
    /// Approved by a user.
    Approved,
    /// Denied by a user.
    Denied,
    /// The per-session approval timeout expired.
    TimedOut,
    /// Stop resolved it.
    CancelledByStop,
    /// A crash or shutdown interrupted the wait.
    Interrupted,
}

/// The last approval resolution of a session (`last_resolved_*`).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ResolvedApproval {
    /// The resolved approval.
    pub approval_id: ApprovalId,
    /// How it ended.
    pub outcome: ApprovalOutcome,
    /// Who resolved it.
    pub by: Actor,
}

/// What stopped waiting for a person with one index update.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Resolutions {
    /// The approval that was resolved.
    pub approval: Option<ResolvedApproval>,
    /// The question which model writes a summary that was answered or withdrawn.
    pub choice: Option<SummaryChoiceId>,
    /// The plan that no longer waits for a decision.
    pub plan: Option<PlanId>,
}

impl Resolutions {
    /// Returns whether nothing stopped waiting.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.approval.is_none() && self.choice.is_none() && self.plan.is_none()
    }
}

/// Opaque encoded domain detail; the runtime owns its format. It can quote tool
/// arguments, so `Debug` prints only its length.
#[derive(Clone, Eq, Hash, PartialEq)]
pub struct AttentionDetail(Vec<u8>);

/// The attention columns of an index row.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct AttentionRecord {
    /// Current state.
    pub state: AttentionState,
    /// When the transition happened.
    pub at: Timestamp,
    /// `attention_seq`: the `change_seq` of the transition.
    pub seq: ChangeSeq,
    /// Encoded detail.
    pub detail: Option<AttentionDetail>,
}

/// One entry of the master-level attention feed.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct AttentionEntry {
    /// The session.
    pub session_id: SessionId,
    /// The session's project.
    pub project_id: ProjectId,
    /// The transition.
    pub record: AttentionRecord,
    /// The session's last approval resolution.
    pub resolved: Option<ResolvedApproval>,
}

/// What an index update does to a row's attention.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum AttentionChange {
    /// Leaves it unchanged.
    Keep,
    /// Records a transition; the store assigns its `attention_seq`.
    Set {
        /// New state.
        state: AttentionState,
        /// When the transition happened.
        at: Timestamp,
        /// Encoded detail.
        detail: Option<AttentionDetail>,
    },
}

impl AttentionDetail {
    /// Largest accepted encoded size.
    pub const MAX_BYTES: usize = 1024;

    /// Returns the encoded bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for AttentionDetail {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "AttentionDetail({} bytes)", self.0.len())
    }
}

impl TryFrom<Vec<u8>> for AttentionDetail {
    type Error = Error;

    fn try_from(value: Vec<u8>) -> Result<Self, Error> {
        if value.len() <= Self::MAX_BYTES {
            Ok(Self(value))
        } else {
            Err(catalog_err!(
                Invalid {
                    field: "attention_detail"
                },
                "attention detail is too large"
            ))
        }
    }
}
