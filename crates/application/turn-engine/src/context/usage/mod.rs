//! How full the model's window is, and when a summary is due.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use session::{AutoHold, ContextStart, re_exports::TurnId};

use super::{
    ASSUMED_BYTES_PER_TOKEN, ContextInput, ContextWindow,
    keep::{Keep, KeepSteps, TokenRate, share},
    select::Selection,
};

pub use sample::RequestModel;
pub(crate) use sample::latest_sample;

mod sample;

/// The share of the input limit a summary must free, and its least size in tokens.
const RESERVE_SHARE: u64 = 8;
const MIN_RESERVE_TOKENS: u64 = 2 * 1024;

/// What moves the summary trigger beside the sizes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SummaryHold {
    /// Nothing.
    #[default]
    None,
    /// The user undid a summary, so the next one waits for the input limit.
    UntilFull,
    /// A summary failed, so the next one waits for this many tokens.
    Until(u64),
}

impl From<ContextStart> for SummaryHold {
    fn from(start: ContextStart) -> Self {
        match start.hold {
            AutoHold::None => Self::None,
            AutoHold::UntilFull => Self::UntilFull,
        }
    }
}

/// What a token count rests on.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TokenBasis {
    /// The provider's numbers; nothing was added since.
    Reported,
    /// The provider's numbers, with an estimate for what changed since.
    Adjusted,
    /// Bytes alone, because no reply with this root and model exists yet.
    Estimated,
}

/// A token count and what it rests on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TokenEstimate {
    /// The tokens.
    pub tokens: u64,
    /// What they rest on.
    pub basis: TokenBasis,
}

/// How full the window is.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum UsageLevel {
    /// Below three quarters of the trigger.
    Plenty,
    /// Close to the trigger.
    Near,
    /// The trigger is reached.
    Due,
    /// The input limit is reached and a summary would not help.
    Full,
}

/// Estimated tokens by what they are for. They add up to the used tokens.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UsageParts {
    /// The system prompt and the tools.
    pub instructions: u64,
    /// The text of the context root.
    pub root: u64,
    /// Messages, replies and older results.
    pub conversation: u64,
    /// The results of the latest step.
    pub latest_results: u64,
}

/// How full the model's window is with the next request, and when a summary is due.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextUsage {
    /// The model's window.
    pub window: ContextWindow,
    /// What the request uses.
    pub used: TokenEstimate,
    /// Tokens kept free for the reply.
    pub reply_reserve: u64,
    /// Tokens a summary must free to be worth it.
    pub summary_reserve: u64,
    /// What holds the trigger off.
    pub hold: SummaryHold,
    /// The used tokens at which a summary is due.
    pub summary_at: u64,
    /// Tokens left until then; zero when it is due.
    pub until_summary: u64,
    /// The coarse level.
    pub level: UsageLevel,
    /// Input tokens the last request read from the provider's cache.
    pub cached: Option<u64>,
    /// What the used tokens are for.
    pub parts: UsageParts,
    /// The oldest turn the request holds, when older ones no longer fit and are left out.
    pub reads_from: Option<TurnId>,
}

impl ContextUsage {
    /// Whether a summary is due. The only trigger check.
    pub const fn summary_due(&self) -> bool {
        self.used.tokens >= self.summary_at
    }

    /// The used tokens in whole percent of the window, rounded down. `None` while its size is
    /// unknown, because the number would be made up.
    pub fn used_percent(&self) -> Option<u16> {
        self.percent(self.used.tokens)
    }

    /// The summary trigger in whole percent of the window, as [`Self::used_percent`].
    pub fn summary_percent(&self) -> Option<u16> {
        self.percent(self.summary_at)
    }

    fn percent(&self, tokens: u64) -> Option<u16> {
        match self.window {
            ContextWindow::Known { tokens: size, .. } => {
                Some(u16::try_from(share(tokens, 100, size)).unwrap_or(u16::MAX))
            }
            ContextWindow::Unknown { .. } => None,
        }
    }
}

/// Measures what `selection` sends.
pub(super) fn measure(input: &ContextInput<'_>, selection: &Selection) -> ContextUsage {
    let bytes = selection.bytes();
    let used = used_tokens(input, selection, bytes);
    let rate = TokenRate {
        tokens: used.tokens,
        bytes,
    };
    let tokens = |part: u64| rate.tokens(part);

    let limit = input.budget.input_limit();
    let reserve = (limit / RESERVE_SHARE).max(MIN_RESERVE_TOKENS);
    let trigger = limit.saturating_sub(reserve);
    let after = Keep::of(selection, KeepSteps::Share, limit, rate).tokens;
    let worth_it = used.tokens.max(trigger).saturating_sub(after) >= reserve;
    let summary_at = match input.hold {
        SummaryHold::None if worth_it => trigger,
        SummaryHold::None | SummaryHold::UntilFull => limit,
        SummaryHold::Until(tokens) => tokens.clamp(trigger, limit),
    };
    let helps = limit.saturating_sub(after) >= reserve / 2;
    let level = if used.tokens >= limit && !helps {
        UsageLevel::Full
    } else if used.tokens >= summary_at {
        UsageLevel::Due
    } else if used.tokens >= summary_at - summary_at / 4 {
        UsageLevel::Near
    } else {
        UsageLevel::Plenty
    };
    let window = input.budget.window();
    let view = &input.view.view;
    ContextUsage {
        window,
        used,
        reply_reserve: match window {
            ContextWindow::Known { tokens, .. } => tokens.saturating_sub(limit),
            ContextWindow::Unknown { .. } => 0,
        },
        summary_reserve: reserve,
        hold: input.hold,
        summary_at,
        until_summary: summary_at.saturating_sub(used.tokens),
        level,
        cached: sample::latest(view, input.model).map(|call| call.usage.usage.cache_read),
        parts: parts(selection, used.tokens, tokens),
        reads_from: selection.reads_from,
    }
}

/// Counts from the newest reply with the same root and model: its input, the output that is
/// sent again, and that request's own ratio for every other difference.
fn used_tokens(input: &ContextInput<'_>, selection: &Selection, bytes: u64) -> TokenEstimate {
    let view = &input.view.view;
    let Some(call) = sample::latest(view, input.model) else {
        let tokens = match sample::latest_of_any(view) {
            Some(call) => share(bytes, call.usage.usage.input, call.usage.context_bytes),
            None => bytes.div_ceil(ASSUMED_BYTES_PER_TOKEN),
        };
        return TokenEstimate {
            tokens,
            basis: TokenBasis::Estimated,
        };
    };
    let usage = call.usage.usage;
    let step = selection.steps.iter().rev();
    let mut step = step.filter(|step| (step.turn, step.round) == (call.turn, call.round));
    let (reply_bytes, output) = match step.next().and_then(|step| step.reply) {
        Some(reply) if reply.reasoning => (reply.bytes, usage.output),
        Some(reply) => (reply.bytes, usage.output.saturating_sub(usage.reasoning)),
        // The reply went back in another form, so its bytes are estimated like all others.
        None => (0, 0),
    };
    let reported = usage.input.saturating_add(output);
    let known = call.usage.context_bytes.saturating_add(reply_bytes);
    let by_ratio = |bytes: u64| share(bytes, usage.input, call.usage.context_bytes);
    let tokens = if bytes >= known {
        reported.saturating_add(by_ratio(bytes - known))
    } else {
        reported.saturating_sub(by_ratio(known - bytes))
    };
    TokenEstimate {
        tokens,
        basis: if bytes == known {
            TokenBasis::Reported
        } else {
            TokenBasis::Adjusted
        },
    }
}

fn parts(selection: &Selection, used: u64, tokens: impl Fn(u64) -> u64) -> UsageParts {
    let instructions = tokens(selection.instructions);
    let root = selection.root.as_ref();
    let root = root.map_or(0, |root| tokens(super::byte_count(root.text.len())));
    let mut steps = selection.steps.iter().rev();
    let latest = steps.find(|step| step.total > step.user);
    let latest_results = latest.map_or(0, |step| tokens(step.results));
    let known = instructions
        .saturating_add(root)
        .saturating_add(latest_results);
    UsageParts {
        instructions,
        root,
        conversation: used.saturating_sub(known),
        latest_results,
    }
}
