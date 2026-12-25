//! Events the core emits for UIs.
use crate::prelude::*;

use std::sync::Arc;

use id_base::{
    ApprovalId, BlockId, DeviceId, ItemId, MasterId, PlanId, SessionId, SummaryChoiceId, SummaryId,
    ToolCallId, TurnId,
};

use super::IntentAction;

use super::attention::{AttentionEntry, Notification};
use super::codes::{
    ApprovalOutcome, BlockKind, OutputStream, SessionStatus, ToolStatus, TurnOutcome, TurnPhase,
    WorkspaceOutcome,
};
use super::connection::MasterPhase;
use super::intent::{IntentId, IntentStatus, RpcFailure};

/// Why a record failed verification.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IntegrityFault {
    /// The record bytes do not decode strictly.
    InvalidRecord,
    /// The redundant `seq` or `hash` copy differs from the record.
    ClaimedMismatch,
    /// A sequence gap or repeat.
    SequenceBreak {
        /// The next sequence the chain allows.
        expected: u64,
        /// The sequence found.
        actual: u64,
    },
    /// `prev_hash` does not link to the previous record.
    PrevHashMismatch,
    /// The record belongs to another session.
    SessionMismatch,
    /// The chain does not start with `SessionCreated`, or has a second one.
    InvalidGenesis,
    /// The chain was created by another master.
    MasterMismatch,
    /// A known kind's body does not decode.
    InvalidBody,
    /// The body refers to something the chain never created.
    InvalidProjection,
    /// `Live` disagrees with the verified head.
    LiveMismatch,
}

/// A record the master sent failed verification; the session stops following.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct IntegrityFailure {
    /// The sequence the failing record claimed.
    pub seq: u64,
    /// Why.
    pub fault: IntegrityFault,
}

/// A frame broke a protocol rule. Never hangs anything: the frame is dropped and
/// a pending request fails.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProtocolViolation {
    /// A response whose `corr` is not in flight.
    UnexpectedCorr {
        /// The `corr`.
        corr: u32,
        /// The frame's kind.
        kind: String,
    },
    /// A response of another kind than the request declares.
    WrongKind {
        /// `corr` of the request.
        corr: u32,
        /// The declared kind.
        expected: String,
        /// The kind that arrived.
        actual: String,
    },
    /// A push that carries a `corr`.
    PushWithCorr {
        /// The `corr`.
        corr: u32,
        /// The push kind.
        kind: String,
    },
    /// A frame that is not valid in the current phase or role.
    UnexpectedFrame {
        /// The frame's kind.
        kind: String,
    },
    /// A push naming a subscription this client never opened.
    UnknownSubscription {
        /// The subscription id.
        sub: u32,
        /// The push kind.
        kind: String,
    },
    /// A frame whose body could not be used.
    MalformedBody {
        /// The frame's kind.
        kind: String,
    },
    /// The master answered a frame of ours with a connection-level error.
    ConnectionError(RpcFailure),
    /// An ephemeral frame named a block the chain never started.
    UnknownBlock {
        /// The block.
        block: BlockId,
    },
    /// Live output named a tool call or action the chain never started.
    UnknownToolCall {
        /// The call id.
        call: ToolCallId,
    },
}

/// What changed in an opened session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionChange {
    /// The local projection was dropped and is being rebuilt: redraw from scratch.
    ProjectionReset,
    /// Title, policy or the known place of the scratch folder changed.
    Metadata,
    /// Status as received.
    Status(SessionStatus),
    /// Subscription state or replay position changed.
    Sync,
    /// Replay finished: from here on, events happen as they commit.
    CaughtUp,
    /// A turn began.
    TurnStarted(TurnId),
    /// A turn's phase or round changed.
    TurnProgress {
        /// The turn.
        turn: TurnId,
        /// Its phase.
        phase: TurnPhase,
    },
    /// A turn ended.
    TurnFinished {
        /// The turn.
        turn: TurnId,
        /// How.
        outcome: TurnOutcome,
    },
    /// The active branch changed.
    ActiveBranch(Option<TurnId>),
    /// A user message was recorded.
    UserMessage(TurnId),
    /// A block opened.
    BlockStarted {
        /// Its turn.
        turn: TurnId,
        /// The block.
        block: BlockId,
        /// Text or thinking.
        kind: BlockKind,
    },
    /// Text to append to an open block's overlay.
    BlockDelta {
        /// Its turn.
        turn: TurnId,
        /// The block.
        block: BlockId,
        /// Last delta this text includes.
        delta_seq: u32,
        /// The text.
        text: String,
    },
    /// The overlay was replaced from a snapshot: redraw it.
    BlockSnapshot {
        /// Its turn.
        turn: TurnId,
        /// The block.
        block: BlockId,
    },
    /// Deltas were lost: the overlay stays as shown until a snapshot or completion.
    BlockFrozen {
        /// Its turn.
        turn: TurnId,
        /// The block.
        block: BlockId,
    },
    /// The block's durable content supersedes the overlay.
    BlockCompleted {
        /// Its turn.
        turn: TurnId,
        /// The block.
        block: BlockId,
    },
    /// The block ended without content.
    BlockAborted {
        /// Its turn.
        turn: TurnId,
        /// The block.
        block: BlockId,
    },
    /// The model requested a tool call.
    ToolRequested {
        /// Its turn.
        turn: TurnId,
        /// The call.
        call: ToolCallId,
    },
    /// A tool call started running.
    ToolStarted {
        /// Its turn.
        turn: TurnId,
        /// The call.
        call: ToolCallId,
    },
    /// Live output of a running tool call or workspace action.
    Output {
        /// Whose output.
        source: OutputSource,
        /// Which stream.
        stream: OutputStream,
        /// The tail restarted at this delta because earlier bytes were lost:
        /// redraw instead of appending.
        restarted: bool,
        /// Stream offset of `data[0]`.
        offset: u64,
        /// Bytes appended to the tail.
        data: Vec<u8>,
    },
    /// Output deltas were lost; the next delta resynchronises the tail.
    OutputGap {
        /// Whose output.
        source: OutputSource,
    },
    /// Argument text the model is still streaming for a call not yet
    /// requested ([`DeltaPreference::OnWithToolArgs`] only). Lossy and never
    /// stored: `ToolRequested` carries the full arguments.
    ///
    /// [`DeltaPreference::OnWithToolArgs`]: crate::view::DeltaPreference::OnWithToolArgs
    ToolArgs {
        /// The call.
        call: ToolCallId,
        /// Earlier argument text of this call was lost before `json`.
        gap: bool,
        /// Appended JSON text.
        json: String,
    },
    /// Argument deltas of a call were dropped by the master.
    ToolArgsGap {
        /// The call.
        call: ToolCallId,
    },
    /// A tool call completed; its durable result supersedes the live output.
    ToolCompleted {
        /// Its turn.
        turn: TurnId,
        /// The call.
        call: ToolCallId,
        /// Status.
        status: ToolStatus,
    },
    /// A tool call waits for approval.
    ApprovalRequested {
        /// Its turn.
        turn: TurnId,
        /// The call.
        call: ToolCallId,
        /// The approval.
        approval: ApprovalId,
    },
    /// An approval was resolved, here or by another client, a stop, a timeout
    /// or a restart.
    ApprovalResolved {
        /// Its turn.
        turn: TurnId,
        /// The call.
        call: ToolCallId,
        /// The approval.
        approval: ApprovalId,
        /// How.
        outcome: ApprovalOutcome,
    },
    /// The model handed in a plan.
    PlanProposed {
        /// Its turn.
        turn: TurnId,
        /// The plan.
        plan: PlanId,
    },
    /// A user accepted or rejected a plan.
    PlanDecided(PlanId),
    /// A summary run started or ended.
    Summary(SummaryId),
    /// What the messages after this turn start from changed.
    ContextRoot(TurnId),
    /// The question which model writes a summary was asked or ended.
    SummaryChoice(SummaryChoiceId),
    /// A new context usage value arrived.
    ContextUsage,
    /// A workspace action started.
    WorkspaceActionStarted(ItemId),
    /// A workspace action finished.
    WorkspaceActionFinished {
        /// The item.
        item: ItemId,
        /// Outcome.
        outcome: WorkspaceOutcome,
    },
}

/// Whose live output a change is about.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OutputSource {
    /// A tool call of a turn.
    Tool {
        /// The turn.
        turn: TurnId,
        /// The call.
        call: ToolCallId,
    },
    /// A workspace-lane action.
    WorkspaceAction(ItemId),
}

/// How a master's attention feed changed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AttentionChange {
    /// A snapshot replaced the feed: redraw it.
    Replaced,
    /// One session transitioned; `resolved` names an approval it settled.
    Entry(Box<AttentionEntry>),
}

/// Something a UI may want to react to. Current state is always available from
/// the views; events say when to look.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClientEvent {
    /// A master's connection phase changed.
    Connection {
        /// The master.
        master: MasterId,
        /// The phase.
        phase: MasterPhase,
    },
    /// The master does not know this device and has no invite to redeem.
    PairingRequired {
        /// The master.
        master: MasterId,
    },
    /// Pairing succeeded; persist the credential and registry entry.
    Paired {
        /// The master.
        master: MasterId,
        /// This device.
        device: DeviceId,
        /// Its name.
        device_name: String,
    },
    /// The invite was refused; a different one is needed.
    PairingFailed {
        /// The master.
        master: MasterId,
        /// What the master said.
        failure: RpcFailure,
    },
    /// The outbox lives in memory only, and a restart loses it.
    OutboxVolatile {
        /// The master.
        master: MasterId,
    },
    /// Cached rows were loaded: the session list reads offline, and this many
    /// cached sessions open without the master.
    CacheLoaded {
        /// The master.
        master: MasterId,
        /// Cached sessions available offline.
        sessions: usize,
    },
    /// An intent advanced.
    Intent {
        /// The intent.
        id: IntentId,
        /// Its status.
        status: IntentStatus,
        /// Mutation target and kind, when still tracked. Reads, lifecycle
        /// requests and surplus mutations evicted from the pending view omit it.
        action: Option<Arc<IntentAction>>,
    },
    /// Projects or session rows changed.
    SessionListChanged {
        /// The master.
        master: MasterId,
    },
    /// An opened session changed.
    Session {
        /// The session.
        session: Q<SessionId>,
        /// What changed.
        change: SessionChange,
    },
    /// A record could not be verified; the session stopped following.
    IntegrityFailed {
        /// The session.
        session: Q<SessionId>,
        /// What failed.
        failure: IntegrityFailure,
    },
    /// An unknown critical record froze the projection; a client upgrade is needed.
    UpgradeRequired {
        /// The session.
        session: Q<SessionId>,
        /// The record's sequence.
        seq: u64,
        /// Its kind number.
        kind: u16,
    },
    /// A `MUST_UNDERSTAND` frame arrived that this build does not know.
    UpgradeRequiredByFrame {
        /// The master.
        master: MasterId,
        /// The frame kind.
        kind: u16,
    },
    /// The master ended or refused this session's subscription, for good.
    SessionGone {
        /// The session.
        session: Q<SessionId>,
    },
    /// A frame broke a protocol rule.
    Protocol {
        /// The master.
        master: MasterId,
        /// What happened.
        violation: ProtocolViolation,
    },
    /// The master's attention feed changed.
    Attention {
        /// The master.
        master: MasterId,
        /// What changed.
        change: AttentionChange,
    },
    /// Something needs the user; fired once per item, never again on replay.
    Notify(Notification),
    /// A followed queue changed, from the feed or from this client's outbox.
    QueueChanged {
        /// The session.
        session: Q<SessionId>,
    },
}
