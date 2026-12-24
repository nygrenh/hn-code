//! Writes the summary that starts a new context root.
//!
//! The session's own model writes it, from the request it would get next, with one message at the
//! end. So the provider's cache of that request still counts. A conversation over the window
//! is read as plain text in parts instead.
use crate::prelude::*;

use std::num::NonZeroU16;

use session::{
    Anchor, KeptMessage, SummaryFailure, SummaryMethod,
    re_exports::{BoundedText, FailureMessage, SummaryFocus, Usage},
};

use crate::{ContextReads, RequestModel, RequestSetup, context::SummarySource};

use instruction::PROMPT_VERSION;

mod instruction;
mod reply;
mod write;

/// What a summary has to work with, read but not yet paid for.
pub struct SummaryDraft {
    source: SummarySource,
    setup: RequestSetup,
    focus: Option<SummaryFocus>,
}

impl std::fmt::Debug for SummaryDraft {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SummaryDraft")
            .field("anchor", &self.source.anchor)
            .field("tokens", &self.source.tokens)
            .finish_non_exhaustive()
    }
}

/// Whether there is something to summarise.
#[derive(Debug)]
pub enum SummaryPlan {
    /// A model can write it.
    Ready(Box<SummaryDraft>),
    /// Everything but the latest step is summarised already, or there is only that step.
    NothingNew,
    /// A summary would be as long as what it replaces.
    TooShort,
}

/// A summary, with what it covers and cost.
#[derive(Clone, Eq, PartialEq)]
pub struct SummaryText {
    /// The last thing it covers.
    pub anchor: Anchor,
    /// The text, at most as long as a user message.
    pub text: String,
    /// Covered user messages that stay word for word, oldest first.
    pub kept: Vec<KeptMessage>,
    /// How much the writer read.
    pub method: SummaryMethod,
    /// Model requests made.
    pub requests: u16,
    /// Their usage together.
    pub usage: Usage,
    /// The model that answered last, when reported.
    pub served_model: Option<BoundedText<128>>,
    /// The upstream provider that answered last, when reported.
    pub served_provider: Option<BoundedText<64>>,
}

impl std::fmt::Debug for SummaryText {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SummaryText")
            .field("anchor", &self.anchor)
            .field("text_bytes", &self.text.len())
            .field("kept", &self.kept.len())
            .field("method", &self.method)
            .field("requests", &self.requests)
            .field("usage", &self.usage)
            .finish_non_exhaustive()
    }
}

/// Why no summary was written, and what trying cost.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SummaryError {
    /// Why. Never `Interrupted`, which only recovery can tell.
    pub failure: SummaryFailure,
    /// A safe human message; `None` after a stop.
    pub message: Option<FailureMessage>,
    /// How much the writer was last given.
    pub method: SummaryMethod,
    /// Model requests made.
    pub requests: u16,
    /// Their usage together.
    pub usage: Usage,
}

/// Reads the branch and decides what a summary by `model` would cover. Calls no model.
///
/// # Errors
///
/// As [`measure_next`](crate::measure_next).
///
/// # Cancellation
///
/// Reads only, so dropping the future changes nothing. `reads` owns the deadlines.
pub async fn plan_summary(
    reads: &dyn ContextReads,
    setup: RequestSetup,
    model: &RequestModel,
    focus: Option<SummaryFocus>,
) -> Result<SummaryPlan, Error> {
    let Some(source) = SummarySource::load(reads, &setup, model).await? else {
        return Ok(SummaryPlan::NothingNew);
    };
    if !source.frees_space(0) {
        return Ok(SummaryPlan::TooShort);
    }
    Ok(SummaryPlan::Ready(Box::new(SummaryDraft {
        source,
        setup,
        focus,
    })))
}

impl SummaryDraft {
    /// The version of the request for a summary.
    pub const PROMPT_VERSION: NonZeroU16 = PROMPT_VERSION;

    /// Estimated tokens of the next request without the summary.
    pub const fn tokens_before(&self) -> u64 {
        self.source.tokens
    }

    /// Whether the next request can hold the whole conversation.
    pub const fn fits(&self) -> bool {
        !self.source.trimmed && self.source.tokens <= self.source.limit()
    }

    /// The model of the newest turn.
    pub const fn last_model(&self) -> &BoundedText<128> {
        &self.source.last_model
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<SummaryDraft>();
    assert_send_sync::<SummaryText>();
    assert_send_sync::<SummaryError>();
};
