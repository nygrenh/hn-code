//! How much context a request may hold.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

/// The default context byte budget.
pub const DEFAULT_CONTEXT_BYTES: u64 = 512 * 1024;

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

/// How much context a request may hold: bytes, plus a token limit estimated from usage.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextBudget {
    max_bytes: u64,
    max_input_tokens: Option<u64>,
    sample: Option<UsageSample>,
    window: Option<(u64, WindowSource)>,
    reply_limit: Option<u32>,
}

impl ContextBudget {
    /// A budget of `max_bytes`, with no token limit.
    pub const fn new(max_bytes: u64) -> Self {
        Self {
            max_bytes,
            max_input_tokens: None,
            sample: None,
            window: None,
            reply_limit: None,
        }
    }

    /// Adds a token limit; it binds once a [`UsageSample`] exists.
    #[must_use]
    pub const fn with_max_input_tokens(mut self, tokens: u64) -> Self {
        self.max_input_tokens = Some(tokens);
        self
    }

    /// Names the model's context window, so requests can tell the room for a reply.
    #[must_use]
    pub const fn with_window(mut self, tokens: u64, source: WindowSource) -> Self {
        self.window = Some((tokens, source));
        self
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

    /// Returns the most bytes any request of this budget may hold.
    pub const fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// Returns the bytes selection may use: the byte limit or the token estimate.
    pub fn effective_bytes(&self) -> u64 {
        let (Some(tokens), Some(sample)) = (self.max_input_tokens, self.sample) else {
            return self.max_bytes;
        };
        let estimate =
            u128::from(tokens) * u128::from(sample.context_bytes) / u128::from(sample.input_tokens);
        u64::try_from(estimate).map_or(self.max_bytes, |bytes| bytes.min(self.max_bytes))
    }

    /// Returns the model's window, or the input limit assumed without one.
    pub const fn window(&self) -> ContextWindow {
        match self.window {
            Some((tokens, source)) => ContextWindow::Known { tokens, source },
            None => ContextWindow::Unknown {
                assumed: self.max_bytes / ASSUMED_BYTES_PER_TOKEN,
            },
        }
    }

    /// Returns the most input tokens a request may use.
    pub fn input_limit(&self) -> u64 {
        self.max_input_tokens.unwrap_or(match self.window() {
            ContextWindow::Known { tokens, .. } => tokens,
            ContextWindow::Unknown { assumed } => assumed,
        })
    }

    pub(crate) const fn window_tokens(&self) -> Option<u64> {
        match self.window {
            Some((tokens, _)) => Some(tokens),
            None => None,
        }
    }

    pub(super) const fn max_input_tokens(&self) -> Option<u64> {
        self.max_input_tokens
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
        Self::new(DEFAULT_CONTEXT_BYTES)
    }
}
