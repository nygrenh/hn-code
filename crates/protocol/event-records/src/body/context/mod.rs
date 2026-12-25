//! Context kinds (0x0500-0x05FF): what a branch's requests start reading from.
use crate::prelude::*;

use id_base::{ContextRootId, ItemId, PlanId, ProfileId, SummaryChoiceId, SummaryId, TurnId};

use crate::{
    AutoHold, BoundedText, BoundedVec, ChoiceEvidence, ChoiceModel, ChoiceOutcome, ContextSeed,
    KeptMessage, SummaryCause, SummaryFailure, SummaryMethod, Usage,
};

event_body!(
    /// `0x0500`: a model began to write a summary of a branch.
    ContextSummaryStarted {
        summary_id: SummaryId,
        /// The `summarise` item, or the item of the turn it runs in.
        item_id: ItemId,
        /// Where its root will be: before a round of this turn, or after the turn.
        at_turn_id: TurnId,
        before_round: Option<u32>,
        cause: SummaryCause,
        /// What the user asked it to pay attention to; only on their command.
        focus: Option<BoundedText<2048>>,
        /// The answer that chose the writer.
        choice_id: Option<SummaryChoiceId>,
        /// The version of the request for a summary.
        prompt_version: u16,
        /// The writer.
        profile_id: ProfileId,
        provider_kind: BoundedText<32>,
        model: BoundedText<128>,
        /// Estimated tokens of the next request without the summary.
        tokens_before: u64,
    }
);

event_body!(
    /// `0x0501`: the summary was not written. Nothing a request reads changed.
    ContextSummaryFailed {
        summary_id: SummaryId,
        failure: SummaryFailure,
        /// A sanitised message.
        message: Option<BoundedText<1024>>,
        /// How much the writer was last given; `None` before its first request.
        method: Option<SummaryMethod>,
        /// Model requests made.
        requests: u16,
        /// Their usage together.
        usage: Usage,
        /// How long the run took.
        latency_ms: u64,
    }
);

event_body!(
    /// `0x0502`, critical: a text replaced everything up to an anchor for later requests.
    ContextRootCreated {
        root_id: ContextRootId,
        previous_root_id: Option<ContextRootId>,
        /// Where it was made: before a round of this turn, or after the turn.
        at_turn_id: TurnId,
        before_round: Option<u32>,
        /// The last thing it covers: a round of this turn, or all of it.
        anchor_turn_id: TurnId,
        anchor_round: Option<u32>,
        seed: ContextSeed,
        /// The plan it starts from, or the accepted plan a summary carries.
        plan_id: Option<PlanId>,
        /// Covered user messages that stay word for word, oldest first.
        kept_messages: BoundedVec<KeptMessage, 128>,
    }
);

event_body!(
    /// `0x0503`, critical: a user chose what follow-ups of a turn start from.
    ContextRootSelected {
        turn_id: TurnId,
        /// `None` reads the whole branch.
        root_id: Option<ContextRootId>,
        hold: AutoHold,
        item_id: ItemId,
    }
);

event_body!(
    /// `0x0504`: a conversation does not fit the model it goes to next, so a user has to choose
    /// which model writes its summary. The item stays queued until then.
    SummaryChoiceAsked {
        choice_id: SummaryChoiceId,
        /// The queued item that waits.
        item_id: ItemId,
        /// The end of the conversation.
        leaf_turn_id: TurnId,
        /// What requests after it start from.
        base_root_id: Option<ContextRootId>,
        /// The model that read the conversation so far.
        old: ChoiceModel,
        /// The model it goes to next.
        new: ChoiceModel,
        /// Estimated tokens of the conversation.
        conversation_tokens: u64,
        /// The most input tokens the new model takes.
        limit_tokens: u64,
        evidence: ChoiceEvidence,
    }
);

event_body!(
    /// `0x0505`: the question was answered or withdrawn. The record's actor did it.
    SummaryChoiceResolved {
        choice_id: SummaryChoiceId,
        outcome: ChoiceOutcome,
    }
);
