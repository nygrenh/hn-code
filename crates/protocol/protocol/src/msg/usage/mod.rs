//! How full the model's context is (0x070A). The master computes every number.
use crate::prelude::*;

use id_base::{ContextRootId, ProfileId, TurnId};
use serde::{Deserialize, Serialize};

use crate::msg::profile::MAX_MODEL;
use crate::types::{TokenBasisCode, UsageLevelCode, WindowSourceCode};
use crate::validate::{BoundReason, bound, text};

/// The window a value was measured against. Variant order is append-only.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum UsageWindowW {
    /// The size is known.
    Known {
        /// Size in tokens.
        tokens: u64,
        /// Where the size came from.
        source: WindowSourceCode,
        /// Used tokens as a share of the size, rounded down.
        used_percent: u16,
        /// The summary trigger as a share of the size, rounded down.
        summary_percent: u16,
    },
    /// The size is unknown, so there is no percentage.
    Unknown {
        /// The input limit assumed instead, in tokens.
        assumed: u64,
    },
}

/// What moves the summary trigger. Variant order is append-only.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum SummaryHoldW {
    /// Nothing.
    None,
    /// The next summary waits for the input limit.
    UntilFull,
    /// The next summary waits for this many tokens.
    Until(u64),
}

/// Estimated tokens by what they are for; they add up to the used tokens.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsagePartsW {
    /// The system prompt and the tools.
    pub instructions: u64,
    /// The summary or plan the context starts from.
    pub root: u64,
    /// Messages, replies and older results.
    pub conversation: u64,
    /// The results of the latest step.
    pub latest_results: u64,
}

/// How full the model's context is with the next request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextUsageW {
    /// The model's window.
    pub window: UsageWindowW,
    /// Tokens the next request uses.
    pub used: u64,
    /// What that count rests on.
    pub basis: TokenBasisCode,
    /// Tokens kept free for the reply.
    pub reply_reserve: u64,
    /// Tokens a summary must free to be worth it.
    pub summary_reserve: u64,
    /// What moves the summary trigger.
    pub hold: SummaryHoldW,
    /// Used tokens at which a summary is due.
    pub summary_at: u64,
    /// Tokens left until then; zero when it is due.
    pub until_summary: u64,
    /// The coarse level.
    pub level: UsageLevelCode,
    /// Tokens the last request read from the provider's cache.
    pub cached: Option<u64>,
    /// What the used tokens are for.
    pub parts: UsagePartsW,
    /// The oldest turn the request holds, when older ones no longer fit and are left out.
    pub reads_from_turn_id: Option<TurnId>,
    /// Head sequence the value was read at.
    pub head_seq: u64,
    /// The active leaf it was measured for.
    pub leaf_turn_id: Option<TurnId>,
    /// The context root it starts from; `None` = the start of the conversation.
    pub context_root_id: Option<ContextRootId>,
    /// The profile it was measured for.
    pub profile_id: ProfileId,
    /// The model, 1..128 bytes.
    pub model: String,
}

impl Validate for ContextUsageW {
    fn validate(&self) -> Result<(), Error> {
        if let UsageWindowW::Known { tokens: 0, .. } = self.window {
            return Err(bound("window.tokens", BoundReason::OutOfRange));
        }
        text("model", &self.model, 1, MAX_MODEL)
    }
}

/// The latest context usage on a session sub (0x070A).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextUsagePush {
    /// The value.
    pub usage: ContextUsageW,
}

impl Validate for ContextUsagePush {
    fn validate(&self) -> Result<(), Error> {
        self.usage.validate()
    }
}

wire_body! {
    ContextUsagePush => CONTEXT_USAGE_PUSH,
}
