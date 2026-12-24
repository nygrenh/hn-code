//! Turn and transcript kinds (0x0100-0x01FF).
use crate::prelude::*;

use id_base::{BlockId, ContextRootId, ItemId, MessageId, PlanId, ProfileId, TurnId};

use crate::{
    AttachmentRef, AutoHold, BlockAbortReason, BlockKind, BoundedText, BoundedVec, Content,
    DiffSummary, Effects, FailureClass, FinishReason, InterruptReason, Mode, ModelCallStatus,
    ReplayContent, ReplyCut, TurnOrigin, TurnOutcome, Usage,
};

event_body!(
    /// `0x0100`, critical: a turn began.
    TurnStarted {
        turn_id: TurnId,
        item_id: ItemId,
        parent_turn_id: Option<TurnId>,
        supersedes_turn_id: Option<TurnId>,
        origin: TurnOrigin,
        retry_of_item: Option<ItemId>,
        profile_id: Option<ProfileId>,
        provider_kind: BoundedText<32>,
        model: BoundedText<128>,
        mode: Mode,
        /// The root its first request starts from; `None` reads the whole branch.
        context_root_id: Option<ContextRootId>,
        auto_hold: AutoHold,
        /// The accepted plan it carries out.
        plan_id: Option<PlanId>,
    }
);

event_body!(
    /// `0x0101`: the user message that opened a turn.
    UserMessage {
        turn_id: TurnId,
        message_id: MessageId,
        content: Content,
        attachments: BoundedVec<AttachmentRef, 16>,
    }
);

event_body!(
    /// `0x0102`: a queued steer delivered into a running turn.
    SteerDelivered {
        turn_id: TurnId,
        item_id: ItemId,
        message_id: MessageId,
        before_round: u32,
        content: Content,
        attachments: BoundedVec<AttachmentRef, 16>,
    }
);

event_body!(
    /// `0x0103`, critical: a turn ended.
    TurnFinished {
        turn_id: TurnId,
        outcome: TurnOutcome,
        /// Set exactly for the `CutOff` outcome.
        cut: Option<ReplyCut>,
        failure_class: Option<FailureClass>,
        message: Option<BoundedText<1024>>,
        /// The provider's own error text: untrusted, shown only as a quote.
        provider_detail: Option<BoundedText<512>>,
        stop_item_id: Option<ItemId>,
        effects: Option<Effects>,
        interrupt_reason: Option<InterruptReason>,
        cleanup_incomplete: bool,
        rounds: u32,
        usage: Usage,
        active_ms: u64,
        wall_ms: u64,
        /// Files of the project folder that differ from before the turn's first write.
        changes: Option<DiffSummary>,
    }
);

event_body!(
    /// `0x0110`: a model call began.
    ModelCallStarted {
        turn_id: TurnId,
        round: u32,
        profile_id: ProfileId,
        model: BoundedText<128>,
        /// The root the request was built from.
        context_root_id: Option<ContextRootId>,
        context_bytes: u64,
        context_turns: u32,
    }
);

event_body!(
    /// `0x0111`: a model call ended.
    ModelCallCompleted {
        turn_id: TurnId,
        round: u32,
        status: ModelCallStatus,
        finish_reason: Option<FinishReason>,
        intent_count: u32,
        error_class: Option<FailureClass>,
        usage: Usage,
        latency_ms: u64,
        first_event_ms: Option<u64>,
        served_model: Option<BoundedText<128>>,
        served_provider: Option<BoundedText<64>>,
        replay: Option<ReplayContent>,
    }
);

event_body!(
    /// `0x0112`: the model round's admitted prefix has ended.
    RoundAdmissionClosed {
        turn_id: TurnId,
        round: u32,
        admission: crate::RoundAdmission,
    }
);

event_body!(
    /// `0x0120`: a streamed block opened.
    BlockStarted {
        turn_id: TurnId,
        block_id: BlockId,
        round: u32,
        ordinal: u32,
        kind: BlockKind,
    }
);

event_body!(
    /// `0x0121`: a streamed block completed.
    BlockCompleted {
        turn_id: TurnId,
        block_id: BlockId,
        content: Content,
        partial: bool,
    }
);

event_body!(
    /// `0x0122`: a streamed block was aborted.
    BlockAborted {
        turn_id: TurnId,
        block_id: BlockId,
        reason: BlockAbortReason,
    }
);
