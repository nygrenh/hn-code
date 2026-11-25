//! Provider-neutral reasoning settings; which ones a kind accepts is checked by
//! [`ModelProfile::from_parts`](crate::ModelProfile::from_parts).
use crate::prelude::*;

use crate::MaxOutputTokens;

named_enum!(
    /// Provider reasoning effort. `Off` in [`ReasoningConfig`] covers "none".
    ReasoningEffort,
    "reasoning_effort" {
        /// Minimal effort.
        Minimal => "minimal",
        /// Low effort.
        Low => "low",
        /// Medium effort.
        Medium => "medium",
        /// High effort.
        High => "high",
        /// Extra-high effort.
        XHigh => "xhigh",
        /// Maximum effort.
        Max => "max",
    }
);

bounded_param!(
    /// A reasoning token budget, bounded like [`MaxOutputTokens`].
    ReasoningBudgetTokens,
    u32,
    "reasoning_budget",
    1,
    MaxOutputTokens::MAX
);

/// How a model is asked to reason.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ReasoningConfig {
    /// Send nothing; the provider default applies.
    #[default]
    Default,
    /// Disable reasoning.
    Off,
    /// Reason at an effort level.
    Effort(ReasoningEffort),
    /// Reason within a token budget.
    Budget(ReasoningBudgetTokens),
}

/// Whether the provider returns reasoning text.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ReasoningVisibility {
    /// Reasoning text is returned.
    #[default]
    Shown,
    /// The model reasons but the provider omits the text.
    Hidden,
}
