//! Pure context assembly over a `ContextView` (S3-1 §2.11, S3-3 §5.2).
use crate::prelude::*;

use std::collections::BTreeMap;

use agent::{ChatRequest, ChatRequestParts, ModelCallRef, ProviderCaps, ToolDescriptor};
use session::re_exports::TurnId;

pub use budget::{
    ASSUMED_BYTES_PER_TOKEN, ContextBudget, ContextWindow, DEFAULT_CONTEXT_BYTES, UsageSample,
    WindowSource,
};
pub(crate) use load::ContextLoader;
pub use load::{MeasuredContext, RequestSetup, measure_next};
pub use parent::{CutOff, ParentEnd};
pub(crate) use render::{MAX_USER_TEXT_BYTES, carries_args, has_args, is_exact};
pub(crate) use source::SummarySource;
pub use texts::BlobTexts;
pub(crate) use texts::decode_prefix;
pub use trim::TrimmedView;
pub(crate) use usage::latest_sample;
pub use usage::{
    ContextUsage, RequestModel, SummaryHold, TokenBasis, TokenEstimate, UsageLevel, UsageParts,
};

pub(crate) use select::Scope;

mod budget;
mod keep;
mod load;
mod notes;
mod parent;
mod render;
mod reply;
mod root;
mod select;
mod source;
mod texts;
mod trim;
mod usage;

/// What the next request of a branch is assembled from.
#[derive(Clone, Debug)]
pub struct ContextInput<'a> {
    /// The context root and the turns after it, oldest first.
    pub view: &'a TrimmedView,
    /// The turn's system prompt.
    pub system: Option<&'a str>,
    /// The tools to offer, the same in every mode.
    pub tools: &'a [ToolDescriptor],
    /// The provider's capabilities.
    pub caps: ProviderCaps,
    /// The budget.
    pub budget: ContextBudget,
    /// Loaded texts of blobs. A message without one renders as its preview, a script as a comment.
    pub blob_texts: &'a BlobTexts,
    /// How the parent of a turn ended, by that turn. One missing here is read from `view`.
    pub parents: &'a BTreeMap<TurnId, ParentEnd>,
    /// The model the request goes to.
    pub model: &'a RequestModel,
    /// What holds automatic summaries off.
    pub hold: SummaryHold,
}

/// An assembled request and what selection did.
#[derive(Clone, Debug)]
pub struct AssembledContext {
    /// The validated request.
    pub request: ChatRequest,
    /// The turns it includes.
    pub turns: u32,
    /// Whether older turns were left out, here or before.
    pub trimmed: bool,
    /// How full the model's window is with it.
    pub usage: ContextUsage,
}

/// Assembles the request of `call`: the context root and the current turn always whole, then
/// older turns, newest first, until the next one no longer fits. System prompt and tools
/// count too.
///
/// Without trimming, the messages of one request start the next one with the same root
/// unchanged. So a turn's messages come only from its own rows and those of the turn before it.
///
/// The root's text opens the first message, then a note when older turns were left out. A turn opens
/// with a note when it is the first one sent, when its mode differs from the turn before, when
/// that turn did not complete, or when it carries out a plan. A turn that failed with
/// `ContextTooLarge` is left out with everything before it, until a later root is made.
///
/// No side effects.
///
/// # Errors
///
/// [`ErrorKind::CorruptView`] when the view does not end with the turn of `call` or a
/// stored value is unusable. [`ErrorKind::Agent`] when the request fails validation,
/// with `ContextTooLarge` when the root and the current turn alone exceed the request bound.
pub fn assemble(call: ModelCallRef, input: &ContextInput<'_>) -> Result<AssembledContext, Error> {
    let current = input.view.view.turns.last();
    if current.map(|turn| turn.turn.turn_id) != Some(call.turn_id()) {
        return Err(no_current_turn());
    }
    let selection = select::select(input, Scope::Request)?;
    let usage = usage::measure(input, &selection);
    let request = ChatRequest::try_new(ChatRequestParts {
        call,
        system: input.system.map(str::to_owned),
        messages: selection.messages,
        tools: input.tools.to_vec(),
    })
    .map_err(Error::from_agent)?;
    Ok(AssembledContext {
        request,
        turns: selection.turns,
        trimmed: selection.trimmed,
        usage,
    })
}

/// Measures the next request of a branch without a call for it, so also between turns. The
/// result equals [`AssembledContext::usage`] for the same input.
///
/// No side effects.
///
/// # Errors
///
/// As [`assemble`], but any end of the view and an empty one are fine.
pub fn measure(input: &ContextInput<'_>) -> Result<ContextUsage, Error> {
    let selection = select::select(input, Scope::Request)?;
    Ok(usage::measure(input, &selection))
}

pub(crate) fn no_current_turn() -> Error {
    turn_engine_err!(
        CorruptView { field: "turns" },
        "context view does not end with the current turn"
    )
}

/// The current turn alone is over the request bound.
pub(crate) fn too_large() -> Error {
    Error::from_agent(agent::Error::new(
        agent::ErrorKind::ContextTooLarge,
        "the turn no longer fits in one request; continue in a new turn",
    ))
}

fn byte_count(bytes: usize) -> u64 {
    u64::try_from(bytes).unwrap_or(u64::MAX)
}
