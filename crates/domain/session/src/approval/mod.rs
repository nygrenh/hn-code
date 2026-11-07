//! The approval state machine: pending until the first writer resolves it (S3-1 §2.9).
use crate::prelude::*;

use event_records::BoundedText;
use id_base::{ApprovalId, ItemId, ToolCallId, TurnId};
use work_queue::AllowRuleSpec;

use crate::{ApprovalResolution, ConflictCurrent};

/// A denial's reason, at most 512 bytes.
pub type DenyReason = BoundedText<512>;

/// A device's answer to a pending approval.
#[derive(Clone, Eq, PartialEq)]
pub enum ApprovalDecision {
    /// Lets the call run.
    Approve {
        /// A rule to add; its id is minted when the answer is applied.
        remember: Option<AllowRuleSpec>,
    },
    /// Refuses the call.
    Deny {
        /// Why.
        reason: Option<DenyReason>,
    },
}

impl std::fmt::Debug for ApprovalDecision {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Approve { .. } => "Approve",
            Self::Deny { .. } => "Deny",
        })
    }
}

/// An approval's state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApprovalState {
    /// Blocks its turn.
    Pending,
    /// Resolved; never changes again.
    Resolved(ApprovalResolution),
}

/// What the aggregate keeps of one approval.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApprovalEntry {
    /// The approval.
    pub approval_id: ApprovalId,
    /// The waiting item.
    pub item_id: ItemId,
    /// The waiting turn.
    pub turn_id: TurnId,
    /// The waiting call.
    pub tool_call_id: ToolCallId,
    /// The state.
    pub state: ApprovalState,
}

impl ApprovalEntry {
    /// Enforces first-writer-wins.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Conflict`] on an already resolved approval, carrying its outcome
    /// in [`ConflictCurrent::Approval`].
    pub fn ensure_pending(&self) -> Result<(), Error> {
        match self.state {
            ApprovalState::Pending => Ok(()),
            ApprovalState::Resolved(resolution) => Err(session_err!(
                Conflict {
                    entity: SessionEntity::Approval,
                    field: "state",
                    current: ConflictCurrent::Approval(resolution.outcome()),
                },
                "approval is already resolved"
            )),
        }
    }
}
