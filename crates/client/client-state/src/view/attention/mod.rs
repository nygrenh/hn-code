//! The per-master attention feed and the notifications derived from it.
use crate::prelude::*;

use id_base::{ApprovalId, ItemId, PlanId, ProjectId, SessionId, SummaryChoiceId, TurnId};
use time_base::Timestamp;

use super::codes::{ApprovalState, Effects, FailureClass};
use super::session::Actor;

/// What a session needs attention for. Unknown states are kept, never projected.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AttentionState {
    /// Nothing.
    None,
    /// An approval is pending.
    AwaitingApproval {
        /// The approval.
        approval: ApprovalId,
        count: u32,
        /// Tool name.
        tool: String,
        /// Argument preview.
        args_preview: String,
    },
    /// A plan waits for an answer.
    PlanReady {
        /// The plan.
        plan: PlanId,
        /// The last turn that ended while it waited.
        turn: Option<TurnId>,
        /// Its title.
        title: String,
    },
    /// A summary waits until somebody chooses the model that writes it.
    AwaitingChoice {
        /// The question.
        choice: SummaryChoiceId,
        /// The model that read the conversation last.
        old_model: String,
        /// The model it does not fit.
        new_model: String,
    },
    /// A turn finished.
    TurnFinished {
        /// The turn.
        turn: TurnId,
    },
    /// A turn failed.
    TurnFailed {
        /// The turn.
        turn: TurnId,
        /// Failure class.
        class: FailureClass,
    },
    /// An item was interrupted by a restart.
    Interrupted {
        /// The item.
        item: ItemId,
        /// Whether effects may have happened.
        effects: Effects,
    },
    /// A state this build does not know, by tag.
    Unknown(u16),
}

/// The approval a transition resolved.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResolvedApprovalView {
    /// The approval.
    pub approval: ApprovalId,
    /// Its resolved state.
    pub state: ApprovalState,
    /// Who resolved it.
    pub by: Option<Actor>,
}

/// One session's attention state as of `seq`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AttentionEntry {
    /// The session.
    pub session: Q<SessionId>,
    /// Its project.
    pub project: ProjectId,
    /// Attention sequence of the transition.
    pub seq: u64,
    /// When the transition happened.
    pub at: Timestamp,
    /// Current state.
    pub state: AttentionState,
    /// The approval this transition resolved.
    pub resolved: Option<ResolvedApprovalView>,
}

/// One master's attention feed: sessions whose state is not `None`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AttentionView {
    /// Entries, newest transition first.
    pub entries: Vec<AttentionEntry>,
    /// Whether the feed has caught up once.
    pub loaded: bool,
    /// Whether the feed is followed at all.
    pub followed: bool,
}

impl AttentionView {
    /// Sessions waiting for an approval.
    pub fn awaiting_approval(&self) -> impl Iterator<Item = &AttentionEntry> {
        self.entries
            .iter()
            .filter(|entry| matches!(entry.state, AttentionState::AwaitingApproval { .. }))
    }
}

/// Why the user should look.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NotifyKind {
    /// A tool call waits for approval.
    AwaitingApproval {
        /// The approval.
        approval: ApprovalId,
        count: u32,
        /// Tool name.
        tool: String,
    },
    /// A plan waits for an answer.
    PlanReady {
        /// The plan.
        plan: PlanId,
        /// Its title.
        title: String,
    },
    /// A summary waits until somebody chooses the model that writes it.
    AwaitingChoice {
        /// The question.
        choice: SummaryChoiceId,
        /// The model that read the conversation last.
        old_model: String,
        /// The model it does not fit.
        new_model: String,
    },
    /// A turn finished.
    TurnFinished {
        /// The turn.
        turn: TurnId,
    },
    /// A turn failed.
    TurnFailed {
        /// The turn.
        turn: TurnId,
        /// Failure class.
        class: FailureClass,
    },
    /// Work was interrupted by a restart.
    Interrupted {
        /// The item.
        item: ItemId,
        /// Whether effects may have happened.
        effects: Effects,
    },
}

/// A notification for the embedder: toast, OS notification or terminal bell.
/// Each one fires once per client run, however often replay repeats it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Notification {
    /// The session.
    pub session: Q<SessionId>,
    /// Its project.
    pub project: ProjectId,
    /// Why.
    pub kind: NotifyKind,
}
