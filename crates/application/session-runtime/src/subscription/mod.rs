//! Session subscriptions: replay, then live durable events and ephemeral deltas (S3-2 §5.2-§5.4).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt,
    sync::Arc,
    time::Duration,
};

use session::{
    SessionDb,
    re_exports::{BlockId, BlockKind, EncodedRecord, EventHash, SummaryId, ToolCallId, TurnId},
};
use tokio::sync::{broadcast, watch};
use turn_engine::TurnPhase;

use crate::{
    ContextUsageView, OutputChunk, StatusView, StatusWatch,
    live::{Live, LiveMsg, LiveSnapshot},
    publish::Notice,
};

mod pump;

/// Whether a subscription carries ephemeral deltas.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeltaMode {
    /// Durable events and status only.
    Off,
    /// Also block deltas, snapshots and turn progress.
    On,
}

/// Where replay starts: after this event. `after_seq = 0` replays from the start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EventCursor {
    /// The last event the subscriber holds.
    pub after_seq: u64,
    /// Its hash, checked against the store when present.
    pub after_hash: Option<EventHash>,
}

/// A subscription request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SubscribeRequest {
    /// The replay cursor.
    pub from: EventCursor,
    /// Whether deltas are wanted.
    pub deltas: DeltaMode,
}

/// An open block's tail for a late joiner (S3-3 §6.2).
#[derive(Clone, Eq, PartialEq)]
pub struct BlockSnapshot {
    /// The turn.
    pub turn_id: TurnId,
    /// The block.
    pub block_id: BlockId,
    /// Text or thinking.
    pub kind: BlockKind,
    /// The last delta the text includes; later deltas follow.
    pub upto_delta_seq: u32,
    /// Bytes before `text` that the snapshot leaves out.
    pub omitted_prefix_bytes: u64,
    /// The tail, at most 24 KiB.
    pub text: String,
}

impl fmt::Debug for BlockSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BlockSnapshot")
            .field("block_id", &self.block_id)
            .field("upto_delta_seq", &self.upto_delta_seq)
            .field("omitted_prefix_bytes", &self.omitted_prefix_bytes)
            .field("text_bytes", &self.text.len())
            .finish_non_exhaustive()
    }
}

/// The stream a [`SubscriptionItem::DeltaGap`] is about.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeltaTarget {
    /// Block text.
    Block(BlockId),
    /// Process output of a call, or of a workspace item by its id's bytes.
    ToolOutput(ToolCallId),
}

/// Why a subscription was reset; the subscriber resubscribes from its own cursor.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ResetReason {
    /// The subscriber fell behind its bounded queue.
    Lagged,
    /// The actor stopped without a clean close.
    SourceRestarted,
}

/// Why a subscription ended for good.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum EndReason {
    /// The actor closed cleanly.
    Shutdown,
}

/// One thing a subscriber receives, in order.
#[derive(Clone, PartialEq)]
pub enum SubscriptionItem {
    /// Contiguous durable records, strictly ascending.
    Events(Vec<EncodedRecord>),
    /// Catch-up is over; `next` is the next sequence.
    Live {
        /// The next sequence.
        next: u64,
    },
    /// The status; sent after `Live` and on every change.
    Status(StatusView),
    /// How full the model's window is; sent after `Status` when known, and on a change.
    /// Values the subscriber was too slow for are skipped.
    Usage(Box<ContextUsageView>),
    /// An open block's tail; deltas after `upto_delta_seq` follow.
    BlockSnapshot(BlockSnapshot),
    /// Text of an open block. A coalesced delta carries the seq of its last part.
    BlockDelta {
        /// The block.
        block_id: BlockId,
        /// The seq of the last delta included.
        delta_seq: u32,
        /// At most 8 KiB.
        text: String,
    },
    /// The running turn's phase.
    Progress {
        /// The turn.
        turn_id: TurnId,
        /// The round.
        round: u32,
        /// The phase.
        phase: TurnPhase,
    },
    /// The running summary's phase.
    SummaryProgress {
        /// The run.
        summary_id: SummaryId,
        /// The phase.
        phase: TurnPhase,
    },
    /// Argument text of a call not yet requested durably.
    ToolArgs {
        /// The call its `ToolCallRequested` will carry.
        tool_call_id: ToolCallId,
        /// Contiguous per call from 1.
        delta_seq: u32,
        /// At most 8 KiB.
        json_text: String,
    },
    /// Running process output at its stream offset; also the resync after a gap.
    ToolOutput(OutputChunk),
    /// Deltas of this target were lost. A block snapshot, or the output tails at
    /// their offsets, follow while it stays open.
    DeltaGap {
        /// What lost deltas.
        target: DeltaTarget,
    },
    /// The subscription is dead; resubscribe from the last durable cursor.
    Reset {
        /// Why.
        reason: ResetReason,
        /// The last durable sequence delivered; advisory.
        resume_from: u64,
    },
    /// The subscription is over.
    Ended {
        /// Why.
        reason: EndReason,
    },
}

impl fmt::Debug for SubscriptionItem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Events(records) => formatter
                .debug_tuple("Events")
                .field(&records.len())
                .finish(),
            Self::Live { next } => formatter.debug_struct("Live").field("next", next).finish(),
            Self::Status(status) => formatter.debug_tuple("Status").field(status).finish(),
            Self::Usage(usage) => formatter.debug_tuple("Usage").field(usage).finish(),
            Self::BlockSnapshot(snapshot) => fmt::Debug::fmt(snapshot, formatter),
            Self::BlockDelta {
                block_id,
                delta_seq,
                text,
            } => formatter
                .debug_struct("BlockDelta")
                .field("block_id", block_id)
                .field("delta_seq", delta_seq)
                .field("text_bytes", &text.len())
                .finish(),
            Self::Progress { round, phase, .. } => formatter
                .debug_struct("Progress")
                .field("round", round)
                .field("phase", phase)
                .finish_non_exhaustive(),
            Self::SummaryProgress { phase, .. } => formatter
                .debug_struct("SummaryProgress")
                .field("phase", phase)
                .finish_non_exhaustive(),
            Self::ToolArgs {
                tool_call_id,
                delta_seq,
                json_text,
            } => formatter
                .debug_struct("ToolArgs")
                .field("tool_call_id", tool_call_id)
                .field("delta_seq", delta_seq)
                .field("json_bytes", &json_text.len())
                .finish(),
            Self::ToolOutput(chunk) => fmt::Debug::fmt(chunk, formatter),
            Self::DeltaGap { target } => formatter
                .debug_struct("DeltaGap")
                .field("target", target)
                .finish(),
            Self::Reset {
                reason,
                resume_from,
            } => formatter
                .debug_struct("Reset")
                .field("reason", reason)
                .field("resume_from", resume_from)
                .finish(),
            Self::Ended { reason } => formatter
                .debug_struct("Ended")
                .field("reason", reason)
                .finish(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Replay,
    Live,
    Done,
}

/// What the actor attaches at registration, in one loop step.
pub(crate) struct Attach {
    pub(crate) db: Arc<dyn SessionDb>,
    pub(crate) store_deadline: Duration,
    pub(crate) page_bytes: u32,
    pub(crate) head_seq: u64,
    pub(crate) head_hash: Option<EventHash>,
    pub(crate) after_seq: u64,
    pub(crate) notices: broadcast::Receiver<Notice>,
    pub(crate) status: StatusWatch,
    pub(crate) usage: watch::Receiver<Option<ContextUsageView>>,
    pub(crate) live: Option<(Arc<Live>, LiveSnapshot, broadcast::Receiver<LiveMsg>)>,
}

/// A live session subscription. Pull-paced: nothing is read before [`Self::next`].
///
/// Memory is bounded by the actor's notifier and delta capacities: a subscriber that
/// falls further behind gets [`SubscriptionItem::Reset`] or [`SubscriptionItem::DeltaGap`].
pub struct Subscription {
    db: Arc<dyn SessionDb>,
    store_deadline: Duration,
    page_bytes: u32,
    head_seq: u64,
    head_hash: Option<EventHash>,
    initial_status: StatusView,
    phase: Phase,
    delivered: u64,
    target: u64,
    notices: broadcast::Receiver<Notice>,
    status: StatusWatch,
    /// `None` once the actor is gone.
    usage: Option<watch::Receiver<Option<ContextUsageView>>>,
    live: Option<(Arc<Live>, broadcast::Receiver<LiveMsg>)>,
    snapshot: LiveSnapshot,
    open: BTreeMap<BlockId, u32>,
    /// Calls and workspace items whose start was delivered and end was not.
    outputs: BTreeSet<ToolCallId>,
    lookahead: Option<LiveMsg>,
    /// A live message waiting for the replay to reach its durable start.
    held: Option<LiveMsg>,
    pending: VecDeque<SubscriptionItem>,
}

impl fmt::Debug for Subscription {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Subscription")
            .field("head_seq", &self.head_seq)
            .field("delivered", &self.delivered)
            .field("phase", &self.phase)
            .field("deltas", &self.live.is_some())
            .finish_non_exhaustive()
    }
}

impl Subscription {
    pub(crate) fn new(attach: Attach) -> Self {
        let (live, snapshot) = match attach.live {
            Some((live, snapshot, receiver)) => (Some((live, receiver)), snapshot),
            None => (None, LiveSnapshot::default()),
        };
        Self {
            db: attach.db,
            store_deadline: attach.store_deadline,
            page_bytes: attach.page_bytes,
            head_seq: attach.head_seq,
            head_hash: attach.head_hash,
            initial_status: attach.status.current(),
            phase: Phase::Replay,
            delivered: attach.after_seq,
            target: attach.head_seq,
            notices: attach.notices,
            status: attach.status,
            usage: Some(attach.usage),
            live,
            snapshot,
            open: BTreeMap::new(),
            outputs: BTreeSet::new(),
            lookahead: None,
            held: None,
            pending: VecDeque::new(),
        }
    }

    /// Returns the head at registration; replay ends there.
    pub const fn head_seq(&self) -> u64 {
        self.head_seq
    }

    /// Returns the hash of the head at registration.
    pub const fn head_hash(&self) -> Option<EventHash> {
        self.head_hash
    }

    /// Whether committed events are known that were not delivered yet.
    pub const fn is_behind(&self) -> bool {
        self.delivered < self.target
    }

    /// Returns the status at registration.
    pub const fn status(&self) -> StatusView {
        self.initial_status
    }
}

const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<Subscription>();
    assert_send::<SubscriptionItem>();
};
