//! How much context a request may hold.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

/// The input tokens assumed for a model whose window is not known.
pub const UNKNOWN_WINDOW_INPUT: u64 = 512 * 1024 / ASSUMED_BYTES_PER_TOKEN;

/// Assumed bytes per token before a provider reported usage.
pub const ASSUMED_BYTES_PER_TOKEN: u64 = 3;

/// One observed model call: how many input tokens a context of some size cost.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UsageSample {
    /// The assembled context size.
    pub context_bytes: u64,
    /// The input tokens the provider reported.
    pub input_tokens: u64,
}

/// Where the size of a model's window came from.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum WindowSource {
    /// The user typed it.
    User,
    /// The model catalogue.
    Catalogue,
    /// The model server.
    Server,
}

/// How many tokens a model reads and writes together.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContextWindow {
    /// The profile names it.
    Known {
        /// Its size.
        tokens: u64,
        /// Where that came from.
        source: WindowSource,
    },
    /// Nothing names it.
    Unknown {
        /// The input limit used instead, never to be shown as the real size.
        assumed: u64,
    },
}

/// How many tokens a request may hold, and what is known about the model's window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextBudget {
    window: ContextWindow,
    input_limit: u64,
    sample: Option<UsageSample>,
    reply_limit: Option<u32>,
}

impl ContextBudget {
    /// A budget of `tokens` for a model whose window nothing names.
    pub const fn assumed(tokens: u64) -> Self {
        Self {
            window: ContextWindow::Unknown { assumed: tokens },
            input_limit: tokens,
            sample: None,
            reply_limit: None,
        }
    }

    /// A budget of `input_limit` tokens, at most all, of a window of `tokens`. The rest is for
    /// the reply.
    pub fn of_window(tokens: u64, source: WindowSource, input_limit: u64) -> Self {
        Self {
            window: ContextWindow::Known { tokens, source },
            input_limit: input_limit.min(tokens),
            sample: None,
            reply_limit: None,
        }
    }

    /// Names the output limit set in the profile, which the provider adapter sends.
    #[must_use]
    pub const fn with_reply_limit(mut self, tokens: u32) -> Self {
        self.reply_limit = Some(tokens);
        self
    }

    /// Records the latest usage. A sample without tokens or bytes is ignored.
    #[must_use]
    pub const fn with_sample(mut self, sample: UsageSample) -> Self {
        if sample.input_tokens > 0 && sample.context_bytes > 0 {
            self.sample = Some(sample);
        }
        self
    }

    /// Returns the model's window, or the input limit assumed without one.
    pub const fn window(&self) -> ContextWindow {
        self.window
    }

    /// Returns the most input tokens a request may use.
    pub const fn input_limit(&self) -> u64 {
        self.input_limit
    }

    pub(crate) const fn window_tokens(&self) -> Option<u64> {
        match self.window {
            ContextWindow::Known { tokens, .. } => Some(tokens),
            ContextWindow::Unknown { .. } => None,
        }
    }

    pub(super) const fn sample(&self) -> Option<UsageSample> {
        self.sample
    }

    pub(crate) const fn reply_limit(&self) -> Option<u32> {
        self.reply_limit
    }
}

impl Default for ContextBudget {
    fn default() -> Self {
        Self::assumed(UNKNOWN_WINDOW_INPUT)
    }
}
