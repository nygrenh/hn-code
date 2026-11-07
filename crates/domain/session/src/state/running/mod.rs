//! The running turn's progress: rounds, open blocks, tool calls, pending approval.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet};

use event_records::{EffectSet, FinishReason};
use id_base::{ApprovalId, AttemptId, BlockId, ItemId, ToolCallId, TurnId};
use work_queue::Mode;

use crate::{ApprovalResolution, ApprovalResolved, ProjectionChange, ToolDecision, TurnRecord};

/// Where a tool call stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolPhase {
    /// Proposed; no approval involved so far.
    Requested,
    /// Waits for its approval.
    AwaitingApproval,
    /// Its approval was granted; it may start.
    Approved,
    /// Its approval ended any other way; it can only complete without running.
    Refused,
    /// Executing.
    Running,
    /// Ended.
    Completed,
}

/// One tool call of the running turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ToolRun {
    /// The round.
    pub round: u32,
    /// The ordinal within the round.
    pub ordinal: u32,
    /// The effects.
    pub effects: EffectSet,
    /// The decision.
    pub decision: ToolDecision,
    /// The phase.
    pub phase: ToolPhase,
    /// The attempt while running.
    pub attempt: Option<AttemptId>,
}

/// The running turn's progress, needed to validate its next event.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunningTurn {
    pub(crate) turn_id: TurnId,
    pub(crate) item_id: ItemId,
    pub(crate) mode: Mode,
    pub(crate) rounds: u32,
    pub(crate) open_round: Option<u32>,
    pub(crate) last_finish: Option<FinishReason>,
    pub(crate) next_ordinal: u32,
    pub(crate) open_blocks: BTreeSet<BlockId>,
    pub(crate) seen_blocks: BTreeSet<BlockId>,
    pub(crate) tools: BTreeMap<ToolCallId, ToolRun>,
    pub(crate) pending_approval: Option<ApprovalId>,
}

impl RunningTurn {
    pub(crate) fn started(turn: &TurnRecord) -> Self {
        Self {
            turn_id: turn.turn_id,
            item_id: turn.item_id,
            mode: turn.mode,
            rounds: 0,
            open_round: None,
            last_finish: None,
            next_ordinal: 0,
            open_blocks: BTreeSet::new(),
            seen_blocks: BTreeSet::new(),
            tools: BTreeMap::new(),
            pending_approval: None,
        }
    }

    /// Returns the turn.
    pub const fn turn_id(&self) -> TurnId {
        self.turn_id
    }

    /// Returns its item.
    pub const fn item_id(&self) -> ItemId {
        self.item_id
    }

    /// Returns the turn's resolved mode.
    pub const fn mode(&self) -> Mode {
        self.mode
    }

    /// Returns the completed rounds.
    pub const fn rounds(&self) -> u32 {
        self.rounds
    }

    /// Returns the round whose model call is open.
    pub const fn open_round(&self) -> Option<u32> {
        self.open_round
    }

    /// Returns the open blocks.
    pub const fn open_blocks(&self) -> &BTreeSet<BlockId> {
        &self.open_blocks
    }

    /// Returns the tool calls.
    pub const fn tools(&self) -> &BTreeMap<ToolCallId, ToolRun> {
        &self.tools
    }

    /// Returns the pending approval.
    pub const fn pending_approval(&self) -> Option<ApprovalId> {
        self.pending_approval
    }

    pub(crate) fn pending_approval_set(&mut self, approval: ApprovalId) {
        self.pending_approval = Some(approval);
    }

    pub(crate) fn approval_ended(&mut self, event: &ApprovalResolved) {
        self.pending_approval = None;
        if let Some(tool) = self.tools.get_mut(&event.tool_call_id) {
            tool.phase = match event.resolution {
                ApprovalResolution::Approved { .. } => ToolPhase::Approved,
                _ => ToolPhase::Refused,
            };
        }
    }

    pub(crate) fn apply(&mut self, change: &ProjectionChange) {
        match change {
            ProjectionChange::ModelCallInserted(call) => self.open_round = Some(call.round),
            ProjectionChange::ModelCallEnded { event, .. } => {
                self.open_round = None;
                self.rounds = event.round;
                self.last_finish = event.finish_reason;
            }
            ProjectionChange::BlockInserted(block) => {
                self.next_ordinal = block.ordinal.saturating_add(1);
                self.open_blocks.insert(block.block_id);
                self.seen_blocks.insert(block.block_id);
            }
            ProjectionChange::BlockEnded { block_id, .. } => {
                self.open_blocks.remove(block_id);
            }
            ProjectionChange::ToolCallInserted(call) => {
                self.tools.insert(
                    call.tool_call_id,
                    ToolRun {
                        round: call.round,
                        ordinal: call.ordinal,
                        effects: call.effects,
                        decision: call.decision,
                        phase: ToolPhase::Requested,
                        attempt: None,
                    },
                );
            }
            ProjectionChange::ToolCallAwaitingApproval { tool_call_id } => {
                self.set_tool(*tool_call_id, ToolPhase::AwaitingApproval, None);
            }
            ProjectionChange::ToolCallRunning {
                tool_call_id,
                attempt_id,
                ..
            } => self.set_tool(*tool_call_id, ToolPhase::Running, Some(*attempt_id)),
            ProjectionChange::ToolCallEnded { event, .. } => {
                self.set_tool(event.tool_call_id, ToolPhase::Completed, None);
            }
            _ => {}
        }
    }

    fn set_tool(&mut self, call: ToolCallId, phase: ToolPhase, attempt: Option<AttemptId>) {
        if let Some(tool) = self.tools.get_mut(&call) {
            tool.phase = phase;
            tool.attempt = attempt;
        }
    }
}
