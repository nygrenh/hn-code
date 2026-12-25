//! `SessionModel`: one opened session's verified chain, projection and overlay.
use crate::prelude::*;

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;

use event_log::{Admission, EncodedRecord, ProjectionGate, UnknownKinds, Verifier};
use id_base::{ApprovalId, BlockId, ItemId, MasterId, SessionId, ToolCallId, TurnId};
use protocol::{
    Archived, Availability, BlockDelta, BlockSnapshot, EventCursor, SessionFlags,
    SessionStatusPush, TurnProgress, WireEvent, WireEventHash,
};

use crate::view::{
    BlockState, BlockView, ChoicesView, IntegrityFailure, KeptRecordView, Mode, OpenBlock,
    PlansView, ProjectionState, SessionChange, SessionStatus, SessionView, StreamState,
    SummariesView, SyncState, TitleSource, TranscriptEntry, TurnPhase, TurnState, WaitingPlanView,
};
use crate::wire::events::{fault_of, verified_record};

pub(crate) use ahead::AheadRead;
pub(crate) use output::UnknownCall;

mod ahead;
mod args;
mod choices;
mod output;
mod plans;
mod project;
mod summaries;

/// Most record bytes kept unprojected in memory; a cache holds them all (P6).
const MAX_KEPT_BYTES: usize = 8 * 1024 * 1024;
/// Most overlay bytes per open block, matching the master's `max_block_bytes`.
const MAX_OVERLAY_BYTES: usize = 8 * 1024 * 1024;

/// An ephemeral frame referred to a block the chain never started.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct UnknownBlock(pub(crate) BlockId);

#[derive(Debug)]
pub(crate) struct SessionModel {
    master: MasterId,
    view: SessionView,
    verifier: Verifier,
    gate: ProjectionGate,
    turn_index: HashMap<TurnId, usize>,
    block_index: HashMap<BlockId, (usize, usize)>,
    tool_index: HashMap<ToolCallId, (usize, usize)>,
    child_index: HashMap<ToolCallId, usize>,
    running_tools: std::collections::HashSet<ToolCallId>,
    tool_ids: std::collections::HashSet<ToolCallId>,
    approval_ids: std::collections::HashSet<ApprovalId>,
    approval_index: HashMap<ApprovalId, ToolCallId>,
    action_index: HashMap<ItemId, usize>,
    /// Last argument-delta sequence per call not yet requested.
    args_seq: BTreeMap<ToolCallId, u32>,
    kept: VecDeque<EncodedRecord>,
    kept_bytes: usize,
    ahead: ahead::Ahead,
}

impl SessionModel {
    pub(crate) fn new(master: MasterId, session: SessionId) -> Self {
        Self {
            master,
            view: SessionView {
                session: Q::new(master, session),
                project: None,
                title: String::new(),
                title_source: TitleSource::None,
                mode: Mode::Ask,
                default_profile: None,
                status: SessionStatus::Idle,
                archived: false,
                unavailable: false,
                head_seq: 0,
                server_head_seq: 0,
                server_pending_approvals: 0,
                oldest_approval: None,
                pending_approval_index: Default::default(),
                sync: SyncState::Detached,
                ahead: None,
                projection: ProjectionState::Current,
                active_leaf: None,
                active_path: Vec::new(),
                turns: Vec::new(),
                kept_records: Vec::new(),
                workspace_actions: Vec::new(),
                plans: PlansView::default(),
                summaries: SummariesView::default(),
                choices: ChoicesView::default(),
                context: None,
                scratch_root: None,
            },
            verifier: Verifier::new(session, UnknownKinds::Keep),
            gate: ProjectionGate::new(),
            turn_index: HashMap::new(),
            block_index: HashMap::new(),
            tool_index: HashMap::new(),
            child_index: HashMap::new(),
            running_tools: Default::default(),
            tool_ids: Default::default(),
            approval_ids: Default::default(),
            approval_index: HashMap::new(),
            action_index: HashMap::new(),
            args_seq: BTreeMap::new(),
            kept: VecDeque::new(),
            kept_bytes: 0,
            ahead: ahead::Ahead::default(),
        }
    }

    /// Notes where the scratch folder is; whether that is news.
    pub(crate) fn set_scratch_root(&mut self, root: Option<&Arc<str>>) -> bool {
        let news = self.view.scratch_root.as_ref() != root;
        self.view.scratch_root = root.cloned();
        news
    }

    pub(crate) const fn view(&self) -> &SessionView {
        &self.view
    }

    /// The durable cursor to resume from.
    pub(crate) fn cursor(&self) -> EventCursor {
        match self.verifier.head() {
            Some(head) => EventCursor {
                after_seq: head.seq().get(),
                after_hash: Some(WireEventHash::from_bytes(head.hash().into_bytes())),
            },
            None => EventCursor {
                after_seq: 0,
                after_hash: None,
            },
        }
    }

    /// A page at the current verified head must carry its exact hash.
    pub(crate) fn matches_read_head(&self, body: &protocol::ServerBody) -> bool {
        let (seq, hash) = match body {
            protocol::ServerBody::ChildrenPage(page) => (page.head_seq, page.head_hash),
            protocol::ServerBody::ScriptsPage(page) => (page.head_seq, page.head_hash),
            protocol::ServerBody::OpenScriptPage(page) => match page.open.as_deref() {
                Some(open) => (open.head_seq, open.head_hash),
                None => return true,
            },
            _ => return true,
        };
        let cursor = self.cursor();
        seq != cursor.after_seq || cursor.after_hash == Some(hash)
    }

    pub(crate) const fn integrity_failed(&self) -> bool {
        matches!(self.view.projection, ProjectionState::IntegrityFailed(_))
    }

    const fn frozen(&self) -> bool {
        !matches!(self.view.projection, ProjectionState::Current)
    }

    /// The exact bytes of a kept record.
    pub(crate) fn kept_bytes(&self, seq: u64) -> Option<&[u8]> {
        self.kept
            .iter()
            .find(|record| record.record().seq().get() == seq)
            .map(EncodedRecord::as_bytes)
    }

    pub(crate) fn set_sync(&mut self, sync: SyncState) {
        self.view.sync = sync;
        if sync == SyncState::Live {
            self.ahead_done();
        }
    }

    pub(crate) fn note_status(&mut self, status: SessionStatus, head_seq: u64) {
        self.view.status = status;
        self.view.server_head_seq = head_seq;
    }

    pub(crate) fn apply_status_push(&mut self, push: &SessionStatusPush) -> SessionStatus {
        let status = SessionStatus::from_code(push.status.get());
        self.note_status(status, push.head_seq);
        self.view.server_pending_approvals = push.pending_approvals;
        self.view.oldest_approval = push.oldest_approval;
        self.view.plans.waiting = push.waiting_plan.map(|plan| WaitingPlanView {
            plan,
            as_of_seq: push.head_seq,
        });
        self.view.choices.waiting = push.open_choice;
        if push.pending_approvals == 0 {
            self.nothing_waits(push.head_seq);
        } else {
            self.expect_waiting(push.pending_approvals, push.oldest_approval);
        }
        self.expect_running(status, push.pending_approvals);
        let SessionFlags {
            archived,
            unavailable,
        } = push.flags;
        self.view.archived = archived == Archived::Yes;
        self.view.unavailable = unavailable == Availability::Unavailable;
        status
    }

    /// Verifies and projects events in order. Stops at the first failure, which
    /// leaves the verified head on the last good record.
    pub(crate) fn apply_events(
        &mut self,
        events: Vec<WireEvent>,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        if self.integrity_failed() {
            return Ok(());
        }
        let result = events
            .into_iter()
            .try_for_each(|event| self.apply_event(event, changes));
        self.prune_ahead();
        if let Err(failure) = result {
            self.fail_integrity(failure);
        }
        result
    }

    /// Records the failure and stops the overlay.
    pub(crate) fn fail_integrity(&mut self, failure: IntegrityFailure) {
        self.view.projection = ProjectionState::IntegrityFailed(failure);
        self.ahead_done();
        self.freeze_streams();
    }

    fn apply_event(
        &mut self,
        event: WireEvent,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let claimed = event.seq;
        let record = verified_record(event)?;
        let mut verifier = self.verifier.clone();
        verifier.push(&record).map_err(|error| IntegrityFailure {
            seq: claimed,
            fault: fault_of(&error),
        })?;
        match self.gate.admit(record.record()) {
            Admission::Project => self.project(&record, changes),
            Admission::Skip | Admission::Frozen => {
                self.keep(record);
                Ok(())
            }
            Admission::UpgradeRequired { seq, kind } => {
                self.view.projection = ProjectionState::UpgradeRequired {
                    seq: seq.get(),
                    kind: kind.code(),
                };
                self.freeze_streams();
                self.keep(record);
                Ok(())
            }
        }?;
        self.verifier = verifier;
        self.view.head_seq = claimed;
        self.view.server_head_seq = self.view.server_head_seq.max(claimed);
        Ok(())
    }

    fn keep(&mut self, record: EncodedRecord) {
        self.view.kept_records.push(KeptRecordView {
            seq: record.record().seq().get(),
            kind: record.record().kind().code(),
        });
        self.kept_bytes = self.kept_bytes.saturating_add(record.as_bytes().len());
        self.kept.push_back(record);
        while self.kept_bytes > MAX_KEPT_BYTES {
            let Some(oldest) = self.kept.pop_front() else {
                break;
            };
            self.kept_bytes = self.kept_bytes.saturating_sub(oldest.as_bytes().len());
            self.view.kept_records.remove(0);
        }
    }

    /// Replaces the overlay. A stale or misdirected snapshot changes nothing.
    pub(crate) fn apply_snapshot(
        &mut self,
        snapshot: BlockSnapshot,
    ) -> Result<Option<SessionChange>, UnknownBlock> {
        if self.frozen() {
            return Ok(None);
        }
        let (turn, block) = self.open_block(snapshot.block_id)?;
        let Some(block) = block else {
            return Ok(None);
        };
        if snapshot.upto_delta_seq < block.last_delta_seq {
            return Ok(None);
        }
        block.text = snapshot.text;
        block.omitted_prefix_bytes = snapshot.omitted_prefix_bytes;
        block.last_delta_seq = snapshot.upto_delta_seq;
        block.stream = StreamState::Live;
        Ok(Some(SessionChange::BlockSnapshot {
            turn,
            block: snapshot.block_id,
        }))
    }

    /// Appends a delta past the overlay's position. Forward jumps are coalesced
    /// deltas; real losses are announced by `DeltaGap`.
    pub(crate) fn apply_delta(
        &mut self,
        delta: BlockDelta,
    ) -> Result<Option<SessionChange>, UnknownBlock> {
        if self.frozen() {
            return Ok(None);
        }
        let (turn, block) = self.open_block(delta.block_id)?;
        let Some(block) = block else {
            return Ok(None);
        };
        if block.stream == StreamState::Frozen || delta.delta_seq <= block.last_delta_seq {
            return Ok(None);
        }
        if block.text.len().saturating_add(delta.text.len()) > MAX_OVERLAY_BYTES {
            block.stream = StreamState::Frozen;
            return Ok(Some(SessionChange::BlockFrozen {
                turn,
                block: delta.block_id,
            }));
        }
        block.text.push_str(&delta.text);
        block.last_delta_seq = delta.delta_seq;
        Ok(Some(SessionChange::BlockDelta {
            turn,
            block: delta.block_id,
            delta_seq: delta.delta_seq,
            text: delta.text,
        }))
    }

    /// Deltas were dropped: keep the text, ignore deltas until a snapshot.
    pub(crate) fn apply_gap(
        &mut self,
        block_id: BlockId,
    ) -> Result<Option<SessionChange>, UnknownBlock> {
        if self.frozen() {
            return Ok(None);
        }
        let (turn, block) = self.open_block(block_id)?;
        let Some(block) = block else {
            return Ok(None);
        };
        block.stream = StreamState::Frozen;
        Ok(Some(SessionChange::BlockFrozen {
            turn,
            block: block_id,
        }))
    }

    /// Latest phase of a running turn; other turns are ignored.
    pub(crate) fn apply_progress(
        &mut self,
        progress: &TurnProgress,
        observed_at: Option<time_base::Timestamp>,
    ) -> Option<SessionChange> {
        let phase = TurnPhase::from_code(progress.phase.get());
        let index = *self.turn_index.get(&progress.turn_id)?;
        let turn = self.view.turns.get_mut(index).map(Arc::make_mut)?;
        let TurnState::Running {
            phase: current,
            round,
            since,
            ahead,
        } = &mut turn.state
        else {
            return None;
        };
        if (*current != Some(phase) || *round != progress.round)
            && let Some(at) = observed_at
        {
            *since = at;
        }
        *current = Some(phase);
        *round = progress.round;
        *ahead = progress.ahead;
        Some(SessionChange::TurnProgress {
            turn: progress.turn_id,
            phase,
        })
    }

    /// The live stream ended: every overlay stays as shown until a new snapshot.
    pub(crate) fn freeze_streams(&mut self) {
        self.freeze_outputs();
        for (turn_index, entry_index) in self.block_index.values() {
            let Some(turn) = self.view.turns.get_mut(*turn_index) else {
                continue;
            };
            let open = matches!(
                turn.entries.get(*entry_index),
                Some(TranscriptEntry::Block(block)) if matches!(block.state, BlockState::Open(_))
            );
            if !open {
                continue;
            }
            if let Some(TranscriptEntry::Block(block)) =
                Arc::make_mut(turn).entries.get_mut(*entry_index)
                && let BlockState::Open(overlay) = &mut block.state
            {
                overlay.stream = StreamState::Frozen;
            }
        }
    }

    /// The block's turn and, if still open, its overlay.
    fn open_block(
        &mut self,
        id: BlockId,
    ) -> Result<(TurnId, Option<&mut OpenBlock>), UnknownBlock> {
        let (turn_index, entry_index) = *self.block_index.get(&id).ok_or(UnknownBlock(id))?;
        let turn = self
            .view
            .turns
            .get_mut(turn_index)
            .ok_or(UnknownBlock(id))?;
        let turn_id = turn.id;
        let entry = Arc::make_mut(turn).entries.get_mut(entry_index);
        match entry {
            Some(TranscriptEntry::Block(BlockView {
                state: BlockState::Open(overlay),
                ..
            })) => Ok((turn_id, Some(overlay))),
            Some(
                TranscriptEntry::Block(BlockView {
                    state: BlockState::Completed { .. } | BlockState::Aborted { .. },
                    ..
                })
                | TranscriptEntry::User(_)
                | TranscriptEntry::Tool(_),
            )
            | None => Ok((turn_id, None)),
        }
    }
}
