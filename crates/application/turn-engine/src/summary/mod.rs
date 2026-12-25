//! Writes the summary that starts a new context root.
//!
//! The session's own model writes it, from the request it would get next, with one message at the
//! end. So the provider's cache of that request still counts. A conversation over the window
//! is read as plain text in parts instead.
use crate::prelude::*;

use std::num::NonZeroU16;

use session::{
    Anchor, ChoiceEvidence, ChoiceSize, KeptMessage, SummaryFailure, SummaryMethod,
    re_exports::{BoundedText, FailureMessage, SummaryFocus, Usage},
};

use crate::{
    ContextReads, RequestModel, RequestSetup,
    context::{ContextLoader, LoadedContext, SummarySource},
    engine::Halt,
};

pub use crate::context::KeepSteps;
pub use size::SummaryForecast;

use instruction::PROMPT_VERSION;

mod instruction;
mod reply;
mod size;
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

/// What a summary is for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SummaryOrder {
    /// What to look at most.
    pub focus: Option<SummaryFocus>,
    /// Which of the newest steps stay.
    pub keep: KeepSteps,
    /// Who reads the conversation after it.
    pub reader: SummaryReader,
    /// Whether the writer refused the conversation for its size in a turn off this branch.
    pub refused: bool,
}

impl SummaryOrder {
    /// The user asked for it, and the writer goes on.
    pub const fn command(focus: Option<SummaryFocus>) -> Self {
        Self {
            focus,
            keep: KeepSteps::Latest,
            reader: SummaryReader::Writer,
            refused: false,
        }
    }

    /// It makes room for the next request of a turn, and the writer goes on.
    pub const fn room() -> Self {
        Self {
            focus: None,
            keep: KeepSteps::Share,
            reader: SummaryReader::Writer,
            refused: false,
        }
    }

    /// The same, for another model that goes on with `input_limit` tokens, and whether that
    /// model refused the conversation for its size.
    #[must_use]
    pub const fn read_by(mut self, input_limit: u64, refused: bool) -> Self {
        self.reader = SummaryReader::Other {
            input_limit,
            refused,
        };
        self
    }

    /// The same, after the writer refused the conversation for its size.
    #[must_use]
    pub const fn after_refusal(mut self, refused: bool) -> Self {
        self.refused = refused;
        self
    }
}

/// The model that goes on from the summary. What stays word for word is sized for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SummaryReader {
    /// The one that writes it.
    Writer,
    /// Another one.
    Other {
        /// The tokens it can be sent.
        input_limit: u64,
        /// Whether it refused the conversation for its size, so it can be sent less.
        refused: bool,
    },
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

impl SummaryError {
    /// A run that `halt` ended before its first request.
    pub(crate) fn unpaid(halt: Halt) -> Self {
        let (failure, message) = match halt {
            Halt::Stop => (SummaryFailure::Stopped, None),
            Halt::Fail(failure) => (SummaryFailure::Model(failure.class), Some(failure.message)),
        };
        Self {
            failure,
            message,
            method: SummaryMethod::Whole,
            requests: 0,
            usage: Usage::default(),
        }
    }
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
    order: SummaryOrder,
) -> Result<SummaryPlan, Error> {
    let mut loader = ContextLoader::default();
    let loaded = loader.load(reads, &setup, Some(model)).await?;
    plan_loaded(loaded, setup, order)
}

/// As [`plan_summary`], for a branch that is read already.
pub(crate) fn plan_loaded(
    loaded: LoadedContext,
    setup: RequestSetup,
    order: SummaryOrder,
) -> Result<SummaryPlan, Error> {
    let Some(source) = SummarySource::of(loaded, &setup, &order)? else {
        return Ok(SummaryPlan::NothingNew);
    };
    if !source.frees_space(0) {
        return Ok(SummaryPlan::TooShort);
    }
    Ok(SummaryPlan::Ready(Box::new(SummaryDraft {
        source,
        setup,
        focus: order.focus,
    })))
}

impl SummaryDraft {
    /// The version of the request for a summary.
    pub const PROMPT_VERSION: NonZeroU16 = PROMPT_VERSION;

    /// Estimated tokens of the next request without the summary.
    pub const fn tokens_before(&self) -> u64 {
        self.source.tokens
    }

    /// The tokens the writer can be sent.
    pub const fn input_limit(&self) -> u64 {
        self.source.limit()
    }

    /// By how much the conversation is too long for the writer's next request; `None` when that
    /// can hold all of it.
    pub fn overflow(&self) -> Option<ChoiceSize> {
        let source = &self.source;
        let limit_tokens = source.budget().input_limit().max(1);
        let size = |conversation_tokens: u64, evidence| ChoiceSize {
            conversation_tokens,
            limit_tokens,
            evidence,
        };
        if source.refused {
            return Some(size(source.tokens.max(1), ChoiceEvidence::Refused));
        }
        let over = limit_tokens.saturating_add(1);
        (source.tokens > limit_tokens)
            .then(|| size(source.tokens.max(over), ChoiceEvidence::Estimated))
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<SummaryDraft>();
    assert_send_sync::<SummaryText>();
    assert_send_sync::<SummaryError>();
};
