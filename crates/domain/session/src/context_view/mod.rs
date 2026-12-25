//! The immutable view context assembly reads (S3-3 §5.2).
use crate::prelude::*;

use std::{fmt, num::NonZeroU32};

use event_records::{BlockKind, BoundedText, Content, ReplayContent, Usage};
use id_base::{ContextRootId, PlanId, ProfileId, TurnId};

use work_queue::FailureClass;

use crate::{Anchor, BlockRecord, BlockState, MessageRecord, ToolCallRecord, TurnRecord};

/// Whether a read keeps thinking blocks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThinkingRead {
    /// Keeps them, because the provider requires their replay.
    Keep,
    /// Leaves them out.
    Skip,
}

/// Where a context read starts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadFrom {
    /// The root in effect after the leaf.
    Exit,
    /// This root, for a turn that will continue from the leaf with it.
    Root(Option<ContextRootId>),
}

/// What the request of a completed round measured.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RoundUsage {
    /// The root it was built from.
    pub root: Option<ContextRootId>,
    /// The profile.
    pub profile_id: ProfileId,
    /// The model.
    pub model: BoundedText<128>,
    /// The size of its request.
    pub context_bytes: u64,
    /// The usage the provider reported.
    pub usage: Usage,
}

/// One completed model call of a branch turn.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RoundRecord {
    /// The round.
    pub round: u32,
    /// Why the model stopped; `None` for a failed call.
    pub finish_reason: Option<event_records::FinishReason>,
    /// The failure class of a failed call.
    pub error_class: Option<FailureClass>,
    /// Count of representable tool intents.
    pub intent_count: u32,
    /// Whether the round admitted all intents or discarded a suffix.
    pub admission: Option<event_records::RoundAdmission>,
    /// The round's opaque reasoning state.
    pub replay: Option<ReplayContent>,
    /// What its request measured.
    pub measured: RoundUsage,
}

/// One turn of a branch: its messages, completed blocks, tool calls and completed rounds.
/// No blob contents.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchTurn {
    /// The turn.
    pub turn: TurnRecord,
    /// Rounds a context root covers. They and the messages before them are left out.
    pub covered_rounds: u32,
    /// User and steer messages, by sequence.
    pub messages: Vec<MessageRecord>,
    /// Completed blocks, by ordinal.
    pub blocks: Vec<BlockRecord>,
    /// Tool calls, by round and ordinal.
    pub tool_calls: Vec<ToolCallRecord>,
    /// Completed model calls, by round.
    pub rounds: Vec<RoundRecord>,
    /// The plan it carries out. Left out with its opening, or when the root presents it.
    pub plan: Option<PlanText>,
}

impl BranchTurn {
    /// Drops what no request shows: covered rounds, open blocks, script children and,
    /// unless kept, thinking.
    pub fn retain_sent(&mut self, thinking: ThinkingRead) {
        let covered = self.covered_rounds;
        self.blocks.retain(|block| {
            block.round > covered
                && block.state == BlockState::Completed
                && (thinking == ThinkingRead::Keep || block.kind != BlockKind::Thinking)
        });
        self.tool_calls
            .retain(|call| call.round > covered && call.origin.parent().is_none());
        self.rounds.retain(|round| round.round > covered);
        self.messages
            .retain(|message| covered == 0 || message.before_round > covered);
        if covered > 0 {
            self.plan = None;
        }
    }
}

/// The text of a plan as a request reads it.
#[derive(Clone, Eq, PartialEq)]
pub struct PlanText {
    /// The plan.
    pub plan_id: PlanId,
    /// Its title.
    pub title: String,
    /// Its text.
    pub body: String,
}

debug_fields!(PlanText: plan_id);

/// The text a root puts in place of what it covers.
#[derive(Clone, Eq, PartialEq)]
pub enum RootText {
    /// A summary.
    Summary {
        /// The summary.
        text: Content,
        /// The accepted plan that goes with it.
        carried_plan: Option<PlanText>,
    },
    /// An accepted plan.
    Plan(PlanText),
}

impl fmt::Debug for RootText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Summary { carried_plan, .. } => formatter
                .debug_struct("Summary")
                .field("carried_plan", carried_plan)
                .finish_non_exhaustive(),
            Self::Plan(plan) => formatter.debug_tuple("Plan").field(plan).finish(),
        }
    }
}

/// A kept user message with how much of it stays.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeptText {
    /// The message.
    pub message: MessageRecord,
    /// Bytes kept from its start; `None` keeps all of it.
    pub kept_bytes: Option<NonZeroU32>,
}

/// A context root as a request reads it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RootView {
    /// The root.
    pub id: ContextRootId,
    /// The last thing it covers.
    pub anchor: Anchor,
    /// Its text.
    pub text: RootText,
    /// Covered user messages that stay, oldest first.
    pub kept: Vec<KeptText>,
}

impl RootView {
    /// Whether its text shows `plan` in full.
    pub fn presents(&self, plan: PlanId) -> bool {
        let shown = match &self.text {
            RootText::Summary { carried_plan, .. } => carried_plan.as_ref(),
            RootText::Plan(shown) => Some(shown),
        };
        shown.is_some_and(|shown| shown.plan_id == plan)
    }
}

/// An automatic summary that failed by itself; nothing was made of it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FailedAttempt {
    /// The writer's profile.
    pub profile_id: ProfileId,
    /// The writer.
    pub model: BoundedText<128>,
    /// Estimated tokens of the request it should have made room for.
    pub tokens: u64,
}

/// What requests on a branch start from and the turns after it, read in one transaction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextView {
    /// The root in effect; `None` reads the whole branch.
    pub root: Option<RootView>,
    /// The turns the root does not cover, oldest first.
    pub turns: Vec<BranchTurn>,
    /// The newest one in these turns since the root was made.
    pub failed_summary: Option<FailedAttempt>,
}

/// Which turn a store reads next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadStep {
    /// Read this turn and push it.
    Turn(TurnId),
    /// Everything needed was read.
    Done,
}

/// Decides how far a store walks up a branch, newest turn first.
#[derive(Debug)]
pub struct ContextReader {
    thinking: ThinkingRead,
    root: Option<RootView>,
    turns: Vec<BranchTurn>,
}

impl ContextReader {
    /// Starts a read below `root`.
    pub const fn new(thinking: ThinkingRead, root: Option<RootView>) -> Self {
        Self {
            thinking,
            root,
            turns: Vec::new(),
        }
    }

    /// Returns the first step for `leaf`.
    pub fn start(&self, leaf: TurnId) -> ReadStep {
        if self.anchor() == Some(Anchor::Turn(leaf)) {
            ReadStep::Done
        } else {
            ReadStep::Turn(leaf)
        }
    }

    /// Adds the turn the last step asked for and returns the next one.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Corrupt`] when the branch ends and the root's anchor was not met.
    pub fn push(&mut self, mut turn: BranchTurn) -> Result<ReadStep, Error> {
        let anchor = self.anchor();
        let at_anchor = anchor.is_some_and(|anchor| anchor.turn() == turn.turn.turn_id);
        if at_anchor {
            turn.covered_rounds = anchor.and_then(Anchor::round).map_or(0, NonZeroU32::get);
        }
        turn.retain_sent(self.thinking);
        let root = self.root.as_ref();
        turn.plan = turn
            .plan
            .filter(|plan| !root.is_some_and(|root| root.presents(plan.plan_id)));
        let parent = turn.turn.parent_turn_id;
        self.turns.push(turn);
        match (parent, anchor) {
            _ if at_anchor => Ok(ReadStep::Done),
            (Some(parent), Some(Anchor::Turn(covered))) if parent == covered => Ok(ReadStep::Done),
            (Some(parent), _) => Ok(ReadStep::Turn(parent)),
            (None, None) => Ok(ReadStep::Done),
            (None, Some(_)) => Err(session_err!(
                Corrupt {
                    entity: SessionEntity::ContextRoot,
                    detail: "anchor"
                },
                "the branch does not reach its context root's anchor"
            )),
        }
    }

    /// Finishes, oldest turn first. `failed_summary` is as [`ContextView::failed_summary`].
    pub fn finish(mut self, failed_summary: Option<FailedAttempt>) -> ContextView {
        self.turns.reverse();
        ContextView {
            root: self.root,
            turns: self.turns,
            failed_summary,
        }
    }

    /// The turns read so far, newest first.
    pub fn turns(&self) -> &[BranchTurn] {
        &self.turns
    }

    fn anchor(&self) -> Option<Anchor> {
        self.root.as_ref().map(|root| root.anchor)
    }
}
