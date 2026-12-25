//! The transcript of one session: durable blocks plus the live overlay.
use crate::prelude::*;

use std::sync::Arc;

use event_records::re_exports::BlobDigest;
use id_base::{
    BlockId, ContextRootId, DeviceId, ItemId, MessageId, PlanId, ProfileId, ProjectId, SessionId,
    ToolCallId, TurnId,
};
use time_base::Timestamp;

use super::choice::ChoicesView;
use super::codes::{
    BlockAbortReason, BlockKind, Effects, FailureClass, InterruptReason, Mode, SessionStatus,
    TitleSource, TurnOrigin, TurnOutcome, TurnPhase,
};
use super::event::IntegrityFailure;
use super::money::CostView;
use super::plan::PlansView;
use super::summary::SummariesView;
use super::tool::{ApprovalView, DiffSummaryView, ToolCallView, WorkspaceActionView};
use super::usage::ContextUsage;

pub use branch::BranchPosition;

mod branch;

/// Who did something.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Actor {
    /// A paired device.
    Device(DeviceId),
    /// The master itself.
    Master,
}

/// A reference to a content-addressed session blob.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct BlobRefView {
    /// SHA-256 of the content.
    pub digest: BlobDigest,
    /// Size in bytes.
    pub size: u64,
    /// Media type.
    pub media_type: String,
}

/// Durable message or block content.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum ContentView {
    /// Markdown or plain text held inline.
    Inline(String),
    /// Stored as a blob; render the preview and fetch lazily.
    Blob {
        /// The blob.
        blob: BlobRefView,
        /// UTF-8 safe prefix of the content.
        preview: String,
    },
}

/// A named attachment.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct AttachmentView {
    /// The blob.
    pub blob: BlobRefView,
    /// Display file name.
    pub name: String,
}

/// How a user message entered its turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MessageOrigin {
    /// The message that opened the turn.
    TurnStart,
    /// A steer delivered before a tool round.
    Steer {
        /// The steered item.
        item_id: ItemId,
        /// The round it preceded.
        before_round: u32,
    },
}

/// A user message in a turn.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UserMessageView {
    /// The message.
    pub message_id: MessageId,
    /// How it entered the turn.
    pub origin: MessageOrigin,
    /// Its content.
    pub content: ContentView,
    /// Its attachments.
    pub attachments: Vec<AttachmentView>,
    /// Who sent it.
    pub sent_by: Actor,
    /// When it was recorded.
    pub at: Timestamp,
}

/// Whether live deltas are still extending an open block or output.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StreamState {
    /// Deltas apply in order.
    #[default]
    Live,
    /// Deltas were lost; the text stays as shown until a snapshot or completion.
    Frozen,
}

/// An open block's ephemeral overlay: snapshot plus deltas, never stored.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenBlock {
    /// Text known so far.
    pub text: String,
    /// Bytes before `text` that a snapshot left out.
    pub omitted_prefix_bytes: u64,
    /// Last delta included in `text`.
    pub last_delta_seq: u32,
    /// Whether deltas still apply.
    pub stream: StreamState,
}

/// A block's durable state; completion supersedes the overlay.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BlockState {
    /// Streaming.
    Open(OpenBlock),
    /// Durably complete.
    Completed {
        /// The full content.
        content: ContentView,
        /// Whether the block was cut short, for example by Stop.
        partial: bool,
    },
    /// Ended without content.
    Aborted {
        /// Why.
        reason: BlockAbortReason,
    },
}

/// One text or thinking block.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BlockView {
    /// The block.
    pub id: BlockId,
    /// Text or thinking.
    pub kind: BlockKind,
    /// Model round.
    pub round: u32,
    /// Position within the round.
    pub ordinal: u32,
    /// State.
    pub state: BlockState,
}

/// One row of a turn, in commit order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TranscriptEntry {
    /// A user message.
    User(UserMessageView),
    /// A model block.
    Block(BlockView),
    /// A tool call with its approval card, at the position it was requested.
    Tool(Box<ToolCallView>),
}

/// Token counters and provider-billed cost.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct UsageView {
    /// Input tokens.
    pub input: u64,
    /// Output tokens.
    pub output: u64,
    /// Reasoning tokens.
    pub reasoning: u64,
    /// Cache-read tokens.
    pub cache_read: u64,
    /// Cache-write tokens.
    pub cache_write: u64,
    /// Amount the provider billed, when reported.
    pub cost: Option<CostView>,
    /// Upstream inference cost of a bring-your-own-key call, when reported.
    pub upstream_cost: Option<CostView>,
}

impl UsageView {
    /// Counters summed, each capped at its largest value; a missing cost adds nothing.
    #[must_use]
    pub fn saturating_add(self, other: Self) -> Self {
        Self {
            input: self.input.saturating_add(other.input),
            output: self.output.saturating_add(other.output),
            reasoning: self.reasoning.saturating_add(other.reasoning),
            cache_read: self.cache_read.saturating_add(other.cache_read),
            cache_write: self.cache_write.saturating_add(other.cache_write),
            cost: CostView::add_optional(self.cost, other.cost),
            upstream_cost: CostView::add_optional(self.upstream_cost, other.upstream_cost),
        }
    }
}

/// One finished model call of a turn.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RoundView {
    /// Model round.
    pub round: u32,
    /// Its usage.
    pub usage: UsageView,
    /// Model that served it, when reported; may differ from the requested one.
    pub served_model: Option<String>,
    /// Upstream provider that served it, when reported.
    pub served_provider: Option<String>,
    /// Representable tool intents returned by the model.
    pub intent_count: u32,
    /// How many model intents were admitted and why the suffix was cut.
    pub admission: Option<event_records::RoundAdmission>,
}

/// How a finished turn ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TurnFinish {
    /// Outcome.
    pub outcome: TurnOutcome,
    /// What cut the last reply off; set exactly for [`TurnOutcome::CutOff`].
    pub cut: Option<event_records::ReplyCut>,
    /// Failure class of a failed turn.
    pub failure_class: Option<FailureClass>,
    /// Sanitised message.
    pub message: Option<String>,
    /// The provider's own error text: untrusted, so show it only as a quote.
    pub provider_detail: Option<String>,
    /// Stop item that ended the turn.
    pub stop_item: Option<ItemId>,
    /// For an interruption: whether effects may have happened.
    pub effects: Option<Effects>,
    /// For an interruption: why.
    pub interrupt_reason: Option<InterruptReason>,
    /// Whether cleanup did not finish.
    pub cleanup_incomplete: bool,
    /// Model rounds run.
    pub rounds: u32,
    /// Time spent working, in milliseconds.
    pub active_ms: u64,
    /// Wall-clock time, in milliseconds.
    pub wall_ms: u64,
    /// The files the turn changed in the project folder.
    pub changes: Option<Box<DiffSummaryView>>,
    /// When it finished.
    pub at: Timestamp,
}

/// Whether a turn is still running.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TurnState {
    /// Running.
    Running {
        /// Latest phase, when the master has reported one.
        phase: Option<TurnPhase>,
        /// Requests before this one while it is queued for the model.
        ahead: Option<u32>,
        /// Latest model round.
        round: u16,
        /// When the current phase and round were first observed.
        since: Timestamp,
    },
    /// Finished.
    Finished(TurnFinish),
}

/// One turn with its entries.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TurnView {
    /// The turn.
    pub id: TurnId,
    /// The work item it ran as.
    pub item_id: ItemId,
    /// Parent turn in the tree.
    pub parent: Option<TurnId>,
    /// The sibling this turn supersedes.
    pub supersedes: Option<TurnId>,
    /// Why it started.
    pub origin: TurnOrigin,
    /// Model profile used.
    pub profile: Option<ProfileId>,
    /// Provider kind.
    pub provider_kind: String,
    /// Model.
    pub model: String,
    /// Mode for this turn.
    pub mode: Mode,
    /// The accepted plan it carries out.
    pub plan: Option<PlanId>,
    /// The context root follow-ups start from; `None` reads the whole branch.
    pub context_root: Option<ContextRootId>,
    /// The root the turn began with.
    pub began_with: Option<ContextRootId>,
    /// Who submitted it.
    pub submitted_by: Actor,
    /// When it started.
    pub started_at: Timestamp,
    /// Running or finished.
    pub state: TurnState,
    /// Token usage so far.
    pub usage: UsageView,
    /// Finished model calls in commit order.
    pub rounds: Vec<RoundView>,
    /// Rows in commit order.
    pub entries: Vec<TranscriptEntry>,
    pub live_children: std::collections::BTreeMap<ToolCallId, ToolCallView>,
}

impl TurnView {
    /// The model that served the latest reporting round.
    pub fn served_model(&self) -> Option<&str> {
        self.rounds
            .iter()
            .rev()
            .find_map(|round| round.served_model.as_deref())
    }

    /// The block with `id`, if it belongs to this turn.
    pub fn block(&self, id: BlockId) -> Option<&BlockView> {
        self.entries.iter().find_map(|entry| match entry {
            TranscriptEntry::Block(block) if block.id == id => Some(block),
            TranscriptEntry::Block(_) | TranscriptEntry::Tool(_) | TranscriptEntry::User(_) => None,
        })
    }

    /// The tool call with `id`, if it belongs to this turn.
    pub fn tool_call(&self, id: ToolCallId) -> Option<&ToolCallView> {
        self.live_children
            .get(&id)
            .or_else(|| self.tool_calls().find(|call| call.id == id))
    }

    pub(crate) fn tool_call_mut(&mut self, id: ToolCallId) -> Option<&mut ToolCallView> {
        if self.live_children.contains_key(&id) {
            return self.live_children.get_mut(&id);
        }
        self.entries.iter_mut().find_map(|entry| match entry {
            TranscriptEntry::Tool(call) if call.id == id => Some(call.as_mut()),
            _ => None,
        })
    }

    /// Live children of one delegated parent.
    pub fn children(&self, parent: ToolCallId) -> impl Iterator<Item = &ToolCallView> {
        self.live_children
            .values()
            .filter(move |child| child.origin.parent() == Some(parent))
    }

    /// The model calls and live children.
    pub fn tool_calls(&self) -> impl Iterator<Item = &ToolCallView> {
        self.entries
            .iter()
            .filter_map(|entry| match entry {
                TranscriptEntry::Tool(call) => Some(call.as_ref()),
                TranscriptEntry::Block(_) | TranscriptEntry::User(_) => None,
            })
            .chain(self.live_children.values())
    }
}

/// Whether the projection follows the chain.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProjectionState {
    /// Every verified record so far is projected or deliberately skipped.
    Current,
    /// An unknown critical kind stopped projection before `seq`; later records
    /// are still verified and kept.
    UpgradeRequired {
        /// The record that froze projection.
        seq: u64,
        /// Its kind number.
        kind: u16,
    },
    /// The master sent a record that failed verification.
    IntegrityFailed(IntegrityFailure),
}

/// How this client's subscription to the session stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SyncState {
    /// No live subscription.
    Detached,
    /// Read from the local cache and re-verified; offline until the master
    /// confirms it on the next subscription.
    Cached,
    /// Requested or replaying.
    CatchingUp,
    /// Replay done; events arrive as they commit.
    Live,
}

/// A record kept but not projected.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct KeptRecordView {
    /// Its position in the chain.
    pub seq: u64,
    /// Its kind number.
    pub kind: u16,
}

/// A snapshot of one opened session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionView {
    /// The session.
    pub session: Q<SessionId>,
    /// Its project, from the first event.
    pub project: Option<ProjectId>,
    /// Title; empty until set.
    pub title: String,
    /// Where the title came from.
    pub title_source: TitleSource,
    /// Session mode.
    pub mode: Mode,
    /// Default model profile.
    pub default_profile: Option<ProfileId>,
    /// Status as received.
    pub status: SessionStatus,
    /// Whether the session is archived.
    pub archived: bool,
    /// Whether the session's actor could not open.
    pub unavailable: bool,
    /// Last verified sequence; 0 before the first event.
    pub head_seq: u64,
    /// Head the master last reported.
    pub server_head_seq: u64,
    pub server_pending_approvals: u32,
    pub oldest_approval: Option<id_base::ApprovalId>,
    pub pending_approval_index: std::collections::BTreeMap<u64, (usize, ToolCallId)>,
    /// Subscription state.
    pub sync: SyncState,
    /// Unverified facts beyond `head_seq`, while catching up.
    pub ahead: Option<Arc<super::AheadView>>,
    /// Whether the projection is still following the chain.
    pub projection: ProjectionState,
    /// Leaf of the active branch.
    pub active_leaf: Option<TurnId>,
    /// Active branch from root to leaf.
    pub active_path: Vec<TurnId>,
    /// Every turn, in start order.
    pub turns: Vec<Arc<TurnView>>,
    /// Records kept but not projected.
    pub kept_records: Vec<KeptRecordView>,
    /// Execute items, in start order.
    pub workspace_actions: Vec<Arc<WorkspaceActionView>>,
    /// Every plan of the session, and which one waits.
    pub plans: PlansView,
    /// Every summary run and context root of the session.
    pub summaries: SummariesView,
    /// Every question which model writes a summary, and which one waits.
    pub choices: ChoicesView,
    /// The last measured context usage; [`Self::context_usage`] says whether it still holds.
    pub context: Option<Box<ContextUsage>>,
    /// Absolute path of the scratch folder on the master; `None` until
    /// [`ReadRequest::GetSession`](super::ReadRequest::GetSession) told it.
    pub scratch_root: Option<Arc<str>>,
}

impl SessionView {
    /// The tool call with `id` and its turn.
    pub fn tool_call(&self, id: ToolCallId) -> Option<(&TurnView, &ToolCallView)> {
        self.turns
            .iter()
            .find_map(|turn| turn.tool_call(id).map(|call| (turn.as_ref(), call)))
    }

    /// Approval cards still waiting for an answer, oldest first.
    pub fn pending_approvals(
        &self,
    ) -> impl Iterator<Item = (&TurnView, &ToolCallView, &ApprovalView)> {
        self.pending_approval_index
            .values()
            .filter_map(|(index, id)| {
                let turn = self.turns.get(*index)?;
                let call = turn.tool_call(*id)?;
                let approval = call
                    .approval
                    .as_ref()
                    .filter(|approval| approval.is_pending())?;
                Some((turn.as_ref(), call, approval))
            })
    }

    /// Rebuilds the pending approval index of a view assembled outside the projection.
    pub fn index_approvals(&mut self) {
        self.pending_approval_index = self
            .turns
            .iter()
            .enumerate()
            .flat_map(|(index, turn)| turn.tool_calls().map(move |call| (index, call)))
            .filter_map(|(index, call)| {
                let approval = call.approval.as_ref().filter(|a| a.is_pending())?;
                Some((approval.requested_seq, (index, call.id)))
            })
            .collect();
    }

    /// The workspace action of `item`.
    pub fn workspace_action(&self, item: ItemId) -> Option<&WorkspaceActionView> {
        self.workspace_actions
            .iter()
            .find(|action| action.item == item)
            .map(Arc::as_ref)
    }

    /// The turn with `id`.
    pub fn turn(&self, id: TurnId) -> Option<&TurnView> {
        self.turns
            .iter()
            .find(|turn| turn.id == id)
            .map(Arc::as_ref)
    }

    /// The turns of the active branch, root first.
    pub fn active_turns(&self) -> impl Iterator<Item = &TurnView> {
        // The path runs in start order, so each search resumes after the last hit.
        let mut next = 0;
        self.active_path.iter().filter_map(move |id| {
            let (before, after) = self.turns.split_at(next);
            let found = after
                .iter()
                .position(|turn| turn.id == *id)
                .map(|at| before.len() + at)
                .or_else(|| before.iter().position(|turn| turn.id == *id))?;
            next = found + 1;
            self.turns.get(found).map(Arc::as_ref)
        })
    }
}
