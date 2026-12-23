//! The immutable view context assembly reads (S3-3 §5.2).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use event_records::{ArgsContent, BlockKind, Content, ReplayBody, ReplayContent};
use id_base::TurnId;

use crate::{BlockRecord, BlockState, MessageRecord, ToolCallRecord, TurnRecord};

/// Default bound on the turns of one branch view.
pub const DEFAULT_MAX_BRANCH_TURNS: usize = 512;

/// What one [`BranchView`] may hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BranchLimits {
    /// Most turns on the path.
    pub max_turns: usize,
    /// Most inline text bytes, newest turns first.
    pub max_bytes: u64,
    /// Keeps thinking blocks, when the provider requires their replay.
    pub include_thinking: bool,
    /// The turn being assembled for: always complete, whatever the budget.
    pub current: Option<TurnId>,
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
}

/// One turn of a branch: its messages, completed blocks, tool calls and completed rounds.
/// No blob contents.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchTurn {
    /// The turn.
    pub turn: TurnRecord,
    /// User and steer messages, by sequence.
    pub messages: Vec<MessageRecord>,
    /// Completed blocks, by ordinal.
    pub blocks: Vec<BlockRecord>,
    /// Tool calls, by round and ordinal.
    pub tool_calls: Vec<ToolCallRecord>,
    /// Completed model calls, by round.
    pub rounds: Vec<RoundRecord>,
}

impl BranchTurn {
    fn inline_bytes(&self) -> u64 {
        let content = |content: &Content| match content {
            Content::Inline(text) => text.len(),
            Content::Blob { preview, .. } => preview.len(),
        };
        let messages: usize = self.messages.iter().map(|m| content(&m.content)).sum();
        let blocks: usize = self
            .blocks
            .iter()
            .filter_map(|block| block.content.as_ref())
            .map(content)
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
        u64::try_from(messages + blocks + tools + replay).unwrap_or(u64::MAX)
    }
}

/// A snapshot of one branch, from root to leaf, read in one transaction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchView {
    /// The turns, root first.
    pub turns: Vec<BranchTurn>,
    /// Whether older turns were cut by a limit.
    pub truncated: bool,
}

/// Whether to read the next older turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BudgetStep {
    /// Read and push the next turn.
    Continue,
    /// The budget is spent; finish.
    Exhausted,
}

/// Applies the selection rule while a store reads turns newest first.
#[derive(Clone, Debug)]
pub struct BranchViewBuilder {
    limits: BranchLimits,
    used: u64,
    turns: Vec<BranchTurn>,
    truncated: bool,
}

impl BranchViewBuilder {
    /// Starts a view.
    pub const fn new(limits: BranchLimits) -> Self {
        Self {
            limits,
            used: 0,
            turns: Vec::new(),
            truncated: false,
        }
    }

    /// Adds the next older turn; a turn over budget is dropped, unless it is current.
    pub fn push(&mut self, mut turn: BranchTurn) -> BudgetStep {
        let include_thinking = self.limits.include_thinking;
        turn.blocks.retain(|block| {
            block.state == BlockState::Completed
                && (include_thinking || block.kind != BlockKind::Thinking)
        });
        turn.tool_calls
            .retain(|call| call.origin.parent().is_none());
        let current = self.limits.current == Some(turn.turn.turn_id);
        if !current && self.turns.len() >= self.limits.max_turns {
            self.truncated = true;
            return BudgetStep::Exhausted;
        }
        let used = self.used.saturating_add(turn.inline_bytes());
        if !current && used > self.limits.max_bytes {
            self.truncated = true;
            return BudgetStep::Exhausted;
        }
        self.used = used;
        self.turns.push(turn);
        BudgetStep::Continue
    }

    /// Marks that the path has more turns than were read.
    pub fn mark_truncated(&mut self) {
        self.truncated = true;
    }

    /// Finishes, root first.
    pub fn finish(mut self) -> BranchView {
        self.turns.reverse();
        BranchView {
            turns: self.turns,
            truncated: self.truncated,
        }
    }
}
