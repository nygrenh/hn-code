//! How full the model's context is, as the master measured it.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use id_base::{ContextRootId, ProfileId, TurnId};

use super::codes::{TokenBasis, UsageLevel, WindowSource};
use super::session::SessionView;

/// The measured context of the next request. Every number comes from the master.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextUsage {
    /// The model's window.
    pub window: UsageWindow,
    /// Tokens of the next request.
    pub used: u64,
    /// What `used` rests on.
    pub basis: TokenBasis,
    /// Tokens kept free for the reply.
    pub reply_reserve: u64,
    /// Tokens a summary must free to be worth it.
    pub summary_reserve: u64,
    /// What moves the summary trigger.
    pub hold: SummaryHold,
    /// Used tokens at which a summary is due.
    pub summary_at: u64,
    /// Tokens left until then; zero when it is due.
    pub until_summary: u64,
    /// How close it is.
    pub level: UsageLevel,
    /// Tokens of the last request the provider read from its cache.
    pub cached: Option<u64>,
    /// What `used` is made of.
    pub parts: UsageParts,
    /// The oldest turn the model still reads, when older ones no longer fit and are left out.
    pub reads_from: Option<TurnId>,
    /// The head this was measured at.
    pub head_seq: u64,
    /// The active leaf it was measured on.
    pub leaf: Option<TurnId>,
    /// The context root the next request starts from.
    pub root: Option<ContextRootId>,
    /// The profile it was measured for.
    pub profile: ProfileId,
    /// Its model.
    pub model: String,
}

/// The model's context window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UsageWindow {
    /// The size is known.
    Known {
        /// Tokens.
        tokens: u64,
        /// Where the size comes from.
        source: WindowSource,
        /// Share of the window in use, in percent.
        used_percent: u16,
        /// Where in the window a summary is written, in percent.
        summary_percent: u16,
    },
    /// The size is not known, so there is no percentage.
    Unknown {
        /// The size the master works with instead.
        assumed: u64,
    },
}

/// Whether automatic summaries are held back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SummaryHold {
    /// They are not.
    None,
    /// Until the window is full.
    UntilFull,
    /// Until this many tokens.
    Until(u64),
}

/// What the used tokens are made of.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UsageParts {
    /// Instructions and tool descriptions.
    pub instructions: u64,
    /// The text the context starts from.
    pub root: u64,
    /// The conversation since.
    pub conversation: u64,
    /// Results the model has not read yet.
    pub latest_results: u64,
}

/// Whether a value describes what the view shows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UsageFreshness {
    /// It was measured on the active branch as shown.
    Current,
    /// It is about another branch or another context start; a new value is on its way.
    Stale,
}

impl SessionView {
    /// The last measured context usage and whether it still describes this view.
    pub fn context_usage(&self) -> Option<(&ContextUsage, UsageFreshness)> {
        let usage = self.context.as_deref()?;
        let root = self
            .active_leaf
            .and_then(|leaf| self.turn(leaf))
            .and_then(|turn| turn.context_root);
        let freshness = if usage.leaf == self.active_leaf && usage.root == root {
            UsageFreshness::Current
        } else {
            UsageFreshness::Stale
        };
        Some((usage, freshness))
    }
}
