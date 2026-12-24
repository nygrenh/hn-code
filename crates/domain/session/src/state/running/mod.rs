//! The running turn's progress: rounds, open blocks, tool calls, pending approval.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet};

use event_records::{
    ApprovalScope, ArgsContent, BoundedText, BoundedVec, EffectSet, FinishReason, ToolSubject,
};
use id_base::{ApprovalId, AttemptId, BlockId, ItemId, ToolCallId, TurnId};
use integrity_base::{BlobDigest, EnvironmentIdentity};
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
}

/// One tool call of the running turn.
#[derive(Clone, Eq, PartialEq)]
pub struct ToolRun {
    /// The round.
    pub round: u32,
    /// The ordinal within the round.
    pub ordinal: u32,
    pub parent: Option<ToolCallId>,
    pub digest: event_records::ChildDigest,
    pub open_children: u32,
    pub name_digest: BlobDigest,
    pub args_digest: BlobDigest,
    pub args_size: u64,
    pub aborted: bool,
    pub resolution: Option<ApprovalResolution>,
    pub approval_id: Option<ApprovalId>,
    pub subject: ToolSubject,
    pub group: event_records::ChildGroup,
    pub environment: Option<EnvironmentIdentity>,
    pub remember_scopes: BoundedVec<ApprovalScope, 3>,
    /// The effects.
    pub effects: EffectSet,
    /// The decision.
    pub decision: ToolDecision,
    /// The phase.
    pub phase: ToolPhase,
    /// The attempt while running.
    pub attempt: Option<AttemptId>,
}

debug_fields!(ToolRun: round, ordinal, parent, effects, decision, phase, attempt);

/// The running turn's progress, needed to validate its next event.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunningTurn {
    pub(crate) turn_id: TurnId,
    pub(crate) item_id: ItemId,
    pub(crate) mode: Mode,
    pub(crate) rounds: u32,
    pub(crate) open_round: Option<u32>,
    pub(crate) last_finish: Option<FinishReason>,
    pub(crate) intent_count: u32,
    pub(crate) admission_closed: bool,
    pub(crate) permission_cutoff: bool,
    pub(crate) next_ordinal: u32,
    pub(crate) open_blocks: BTreeSet<BlockId>,
    pub(crate) seen_blocks: BTreeSet<BlockId>,
    pub(crate) tools: BTreeMap<ToolCallId, ToolRun>,
    pub(crate) next_model_ordinal: u32,
    pub(crate) world_changing_started: bool,
    pub(crate) active_parent: Option<ToolCallId>,
    pub(crate) pending_approvals: BTreeMap<event_records::EventSeq, ApprovalId>,
    pub(crate) approval_requests: BTreeMap<ApprovalId, event_records::EventSeq>,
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
            intent_count: 0,
            admission_closed: true,
            permission_cutoff: false,
            next_ordinal: 0,
            open_blocks: BTreeSet::new(),
            seen_blocks: BTreeSet::new(),
            tools: BTreeMap::new(),
            next_model_ordinal: 0,
            world_changing_started: false,
            active_parent: None,
            pending_approvals: BTreeMap::new(),
            approval_requests: BTreeMap::new(),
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

    /// Whether `round` may start now: it is the next one and everything before it closed.
    pub(crate) fn may_open(&self, round: u32) -> bool {
        self.open_round.is_none()
            && self.admission_closed
            && self.tools.is_empty()
            && self.rounds.checked_add(1) == Some(round)
    }

    /// Returns the open blocks.
    pub const fn open_blocks(&self) -> &BTreeSet<BlockId> {
        &self.open_blocks
    }

    /// Returns the tool calls.
    pub const fn tools(&self) -> &BTreeMap<ToolCallId, ToolRun> {
        &self.tools
    }

    /// Number of representable intents in the last completed round.
    pub const fn intent_count(&self) -> u32 {
        self.intent_count
    }

    /// The admitted prefix of the last completed round.
    pub const fn admitted_count(&self) -> u32 {
        self.next_model_ordinal
    }

    /// Whether the last completed round's admission is closed.
    pub const fn admission_closed(&self) -> bool {
        self.admission_closed
    }

    /// Whether a permission denial has cut off this round's remaining intents.
    pub const fn permission_cutoff(&self) -> bool {
        self.permission_cutoff
    }

    /// Whether a world-changing call started during the turn.
    pub const fn world_changing_started(&self) -> bool {
        self.world_changing_started
    }

    /// Returns the pending approval.
    pub fn pending_approval(&self) -> Option<ApprovalId> {
        self.pending_approvals.values().next().copied()
    }

    /// Number of pending approvals.
    pub fn pending_approval_count(&self) -> usize {
        self.pending_approvals.len()
    }

    /// Pending approvals in request order.
    pub fn pending_approvals(&self) -> impl Iterator<Item = ApprovalId> + '_ {
        self.pending_approvals.values().copied()
    }

    pub(crate) fn pending_approval_set(
        &mut self,
        approval: ApprovalId,
        seq: event_records::EventSeq,
    ) {
        self.pending_approvals.insert(seq, approval);
        self.approval_requests.insert(approval, seq);
    }

    pub(crate) fn approval_ended(&mut self, event: &ApprovalResolved) {
        if let Some(seq) = self.approval_requests.remove(&event.approval_id) {
            self.pending_approvals.remove(&seq);
        }
        if let Some(tool) = self.tools.get_mut(&event.tool_call_id) {
            tool.resolution = Some(event.resolution);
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
                self.intent_count = event.intent_count;
                self.admission_closed = event.finish_reason != Some(FinishReason::ToolUse);
            }
            ProjectionChange::ModelAdmissionClosed { .. } => self.admission_closed = true,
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
                        ordinal: call.origin.ordinal(),
                        parent: call.origin.parent(),
                        digest: event_records::ChildDigest::default(),
                        open_children: 0,
                        name_digest: BlobDigest::of(call.tool_name.as_str().as_bytes()),
                        args_digest: args_identity(&call.args).0,
                        args_size: args_identity(&call.args).1,
                        aborted: false,
                        resolution: None,
                        approval_id: None,
                        subject: call.subject.clone(),
                        group: event_records::ChildGroup::from_name(call.tool_name.as_str()),
                        environment: call.environment,
                        remember_scopes: BoundedVec::default(),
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
            } => {
                self.set_tool(*tool_call_id, ToolPhase::Running, Some(*attempt_id));
            }
            ProjectionChange::ToolCallEnded { event, .. } => {
                self.tools.remove(&event.tool_call_id);
            }
            ProjectionChange::ToolProgressChanged { progress, .. } => self.apply_progress(progress),
            _ => {}
        }
    }

    pub(crate) fn apply_progress(&mut self, progress: &crate::RunningToolProgress) {
        self.next_model_ordinal = progress.next_model_ordinal;
        self.permission_cutoff = progress.permission_cutoff;
        self.world_changing_started = progress.world_changing_started;
        self.active_parent = progress.active_parent.as_ref().map(|parent| parent.parent);
        if let Some(parent) = &progress.active_parent
            && let Some(tool) = self.tools.get_mut(&parent.parent)
        {
            tool.digest = parent.digest.clone();
            tool.open_children = parent.open_children;
            tool.aborted = parent.aborted;
        }
    }

    pub(crate) fn progress_after(
        &self,
        event: &crate::SessionEvent,
    ) -> Option<crate::RunningToolProgress> {
        use crate::SessionEvent as Event;
        let mut progress = crate::RunningToolProgress {
            next_model_ordinal: self.next_model_ordinal,
            permission_cutoff: self.permission_cutoff,
            world_changing_started: self.world_changing_started,
            active_parent: self.active_parent.and_then(|id| {
                self.tools.get(&id).map(|tool| crate::ActiveParentProgress {
                    parent: id,
                    digest: tool.digest.clone(),
                    open_children: tool.open_children,
                    aborted: tool.aborted,
                })
            }),
        };
        match event {
            Event::ModelCallCompleted(_) => {
                progress.next_model_ordinal = 0;
                progress.permission_cutoff = false;
            }
            Event::ToolCallRequested(request) => {
                if request.origin.parent().is_none() {
                    progress.next_model_ordinal += 1;
                    progress.active_parent = Some(crate::ActiveParentProgress {
                        parent: request.tool_call_id,
                        digest: event_records::ChildDigest::default(),
                        open_children: 0,
                        aborted: false,
                    });
                } else {
                    let parent = progress.active_parent.as_mut()?;
                    parent.open_children += 1;
                    parent.digest.total += 1;
                    parent
                        .digest
                        .group_mut(event_records::ChildGroup::from_name(
                            request.tool_name.as_str(),
                        ))
                        .admitted += 1;
                    parent.digest.peak_open = parent.digest.peak_open.max(parent.open_children);
                }
            }
            Event::ToolCallStarted(event) => {
                let tool = self.tools.get(&event.tool_call_id)?;
                if tool.parent.is_some() {
                    let parent = progress.active_parent.as_mut()?;
                    parent.digest.started += 1;
                    parent.digest.group_mut(tool.group).started += 1;
                    parent.digest.world_changing_started |= tool.effects.bits() & !1 != 0;
                    progress.world_changing_started |= parent.digest.world_changing_started;
                }
            }
            Event::ToolCallCompleted(event) => {
                let tool = self.tools.get(&event.tool_call_id)?;
                if tool.parent.is_some() {
                    let parent = progress.active_parent.as_mut()?;
                    parent.open_children -= 1;
                    fold_completion(&mut parent.digest, tool, event);
                    if event.status == event_records::ToolStatus::NotPermitted {
                        parent.aborted = true;
                        progress.permission_cutoff = true;
                    }
                } else {
                    progress.active_parent = None;
                }
            }
            Event::ApprovalResolved(event)
                if matches!(
                    event.resolution,
                    ApprovalResolution::Denied | ApprovalResolution::TimedOut
                ) =>
            {
                let parent = progress.active_parent.as_mut()?;
                parent.aborted = true;
                progress.permission_cutoff = true;
            }
            _ => return None,
        }
        Some(progress)
    }

    fn set_tool(&mut self, call: ToolCallId, phase: ToolPhase, attempt: Option<AttemptId>) {
        if let Some(tool) = self.tools.get_mut(&call) {
            tool.phase = phase;
            tool.attempt = attempt;
        }
    }
}

fn fold_completion(
    digest: &mut event_records::ChildDigest,
    tool: &ToolRun,
    event: &crate::ToolCallCompleted,
) {
    use event_records::ToolStatus as S;
    match event.status {
        S::Ok => digest.ok += 1,
        S::Error => digest.error += 1,
        S::TimedOut => digest.timed_out += 1,
        S::Cancelled => digest.cancelled += 1,
        S::Interrupted => digest.interrupted += 1,
        S::NotPermitted => digest.not_permitted += 1,
        S::Denied => digest.denied += 1,
        S::ApprovalTimedOut => digest.approval_timed_out += 1,
        S::WorkspaceBusy => digest.workspace_busy += 1,
        S::ResourceBusy => digest.resource_busy += 1,
        S::EnvironmentChanged => digest.environment_changed += 1,
        S::Unknown(_) => {}
    }
    let nonzero = event.exit_code.is_some_and(|code| code != 0);
    if nonzero {
        digest.nonzero_exit += 1;
    }
    let group = digest.group_mut(tool.group);
    if let Some(count) = event
        .status
        .code()
        .checked_sub(1)
        .and_then(|index| group.statuses.get_mut(usize::from(index)))
    {
        *count += 1;
    }
    if nonzero {
        group.nonzero_exit += 1;
    }
    let partial = if event.partial_effects == work_queue::Effects::Possible {
        digest.partial_effects = event_records::Effects::Possible;
        event_records::Effects::Possible
    } else {
        event_records::Effects::None
    };
    if event.status != S::Ok || nonzero || partial == event_records::Effects::Possible {
        let retained = digest.notable.push_if_room(event_records::NotableChild {
            id: event.tool_call_id,
            ordinal: tool.ordinal,
            group: tool.group,
            status: event.status,
            exit_code: event.exit_code,
            partial_effects: partial,
        });
        if !retained {
            digest.notable_omitted += 1;
        }
    }
}

pub(crate) fn args_identity(args: &ArgsContent) -> (BlobDigest, u64) {
    match args {
        ArgsContent::Inline(text) => (
            BlobDigest::of(text.as_str().as_bytes()),
            text.as_str().len() as u64,
        ),
        ArgsContent::Blob { blob, .. } => (blob.digest, blob.size),
    }
}
