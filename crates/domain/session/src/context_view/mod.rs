//! The immutable view context assembly reads (S3-3 §5.2).
use crate::prelude::*;

use std::{fmt, num::NonZeroU32};

use event_records::{
    ArgsContent, BlockKind, BoundedText, Content, ReplayBody, ReplayContent, Usage,
};
use id_base::{ContextRootId, PlanId, ProfileId, TurnId};

use crate::{Anchor, BlockRecord, BlockState, MessageRecord, ToolCallRecord, TurnRecord};

/// Counted for each turn beside its texts, so that a read of tiny turns is bounded too.
const TURN_BYTES: u64 = 256;

/// Whether a read keeps thinking blocks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThinkingRead {
    /// Keeps them, because the provider requires their replay.
    Keep,
    /// Leaves them out.
    Skip,
}

/// What one [`ContextRead`] may hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextLimits {
    /// Most inline text bytes. The leaf is read whole, whatever its size.
    pub max_bytes: u64,
    /// What happens to thinking blocks.
    pub thinking: ThinkingRead,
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

    fn inline_bytes(&self) -> u64 {
        let messages: usize = self
            .messages
            .iter()
            .map(|message| content_bytes(&message.content))
            .sum();
        let blocks: usize = self
            .blocks
            .iter()
            .filter_map(|block| block.content.as_ref())
            .map(content_bytes)
            .sum();
        let tools: usize = self
            .tool_calls
            .iter()
            .map(|call| {
                let args = match &call.args {
                    ArgsContent::Inline(text) => text.len(),
                    ArgsContent::Blob { preview, .. } => preview.len(),
                };
                args + call.summary.as_ref().map_or(0, |text| text.len())
                    + call.output_preview.as_ref().map_or(0, |text| text.len())
            })
            .sum();
        let replay: usize = self
            .rounds
            .iter()
            .filter_map(|round| round.replay.as_ref())
            .map(|replay| match &replay.body {
                ReplayBody::Inline(text) => text.len(),
                ReplayBody::Blob(_) => 0,
            })
            .sum();
        let plan = self.plan.as_ref().map_or(0, PlanText::bytes);
        byte_count(messages + blocks + tools + replay + plan)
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

impl PlanText {
    const fn bytes(&self) -> usize {
        self.title.len() + self.body.len()
    }
}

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

    fn inline_bytes(&self) -> u64 {
        let text = match &self.text {
            RootText::Summary { text, carried_plan } => {
                content_bytes(text) + carried_plan.as_ref().map_or(0, PlanText::bytes)
            }
            RootText::Plan(plan) => plan.bytes(),
        };
        let kept: usize = self
            .kept
            .iter()
            .map(|kept| content_bytes(&kept.message.content))
            .sum();
        byte_count(text + kept)
    }
}

/// What requests on a branch start from and the turns after it, read in one transaction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextView {
    /// The root in effect; `None` reads the whole branch.
    pub root: Option<RootView>,
    /// The turns the root does not cover, oldest first.
    pub turns: Vec<BranchTurn>,
}

/// The answer to a context read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ContextRead {
    /// Everything since the root's anchor.
    Fits(ContextView),
    /// The limit was reached before the anchor.
    DoesNotFit {
        /// Bytes counted when the read stopped, over the limit.
        bytes: u64,
        /// The root with the newest turns that fit.
        newest: ContextView,
    },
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
    limits: ContextLimits,
    root: Option<RootView>,
    bytes: u64,
    turns: Vec<BranchTurn>,
    full: bool,
}

impl ContextReader {
    /// Starts a read below `root`.
    pub fn new(limits: ContextLimits, root: Option<RootView>) -> Self {
        Self {
            limits,
            bytes: root.as_ref().map_or(0, RootView::inline_bytes),
            root,
            turns: Vec::new(),
            full: false,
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
        turn.retain_sent(self.limits.thinking);
        let root = self.root.as_ref();
        turn.plan = turn
            .plan
            .filter(|plan| !root.is_some_and(|root| root.presents(plan.plan_id)));
        self.bytes = self
            .bytes
            .saturating_add(TURN_BYTES)
            .saturating_add(turn.inline_bytes());
        if !self.turns.is_empty() && self.bytes > self.limits.max_bytes {
            self.full = true;
            return Ok(ReadStep::Done);
        }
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

    /// Finishes, oldest turn first.
    pub fn finish(mut self) -> ContextRead {
        self.turns.reverse();
        let view = ContextView {
            root: self.root,
            turns: self.turns,
        };
        if self.full {
            ContextRead::DoesNotFit {
                bytes: self.bytes,
                newest: view,
            }
        } else {
            ContextRead::Fits(view)
        }
    }

    fn anchor(&self) -> Option<Anchor> {
        self.root.as_ref().map(|root| root.anchor)
    }
}

fn content_bytes(content: &Content) -> usize {
    match content {
        Content::Inline(text) => text.len(),
        Content::Blob { preview, .. } => preview.len(),
    }
}

fn byte_count(bytes: usize) -> u64 {
    u64::try_from(bytes).unwrap_or(u64::MAX)
}
