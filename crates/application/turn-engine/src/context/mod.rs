//! Pure context assembly over a `ContextView` (S3-1 §2.11, S3-3 §5.2).
use crate::prelude::*;

use std::collections::BTreeMap;

use agent::{ChatRequest, ChatRequestParts, ModelCallRef, ProviderCaps, ToolDescriptor};
use session::{ContextView, re_exports::TurnId};

pub use budget::{
    ASSUMED_BYTES_PER_TOKEN, ContextBudget, ContextWindow, UNKNOWN_WINDOW_INPUT, UsageSample,
    WindowSource,
};
pub use keep::KeepSteps;
pub(crate) use load::{ContextLoader, LoadedContext};
pub use load::{MeasuredContext, RequestSetup, measure_next};
pub use parent::{CutOff, ParentEnd};
pub(crate) use render::{MAX_USER_TEXT_BYTES, carries_args, has_args, is_exact};
pub(crate) use source::SummarySource;
pub use texts::BlobTexts;
pub(crate) use texts::decode_prefix;
pub(crate) use usage::latest_sample;
pub use usage::{
    ContextUsage, RequestModel, SummaryHold, TokenBasis, TokenEstimate, UsageLevel, UsageParts,
};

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
mod usage;

/// What the next request of a branch is assembled from.
#[derive(Clone, Debug)]
pub struct ContextInput<'a> {
    /// The context root and the turns after it, oldest first.
    pub view: &'a ContextView,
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

/// An assembled request and what it holds.
#[derive(Clone, Debug)]
pub struct AssembledContext {
    /// The validated request.
    pub request: ChatRequest,
    /// The turns it includes.
    pub turns: u32,
    /// How full the model's window is with it.
    pub usage: ContextUsage,
}

/// Assembles the request of `call`: the context root and every turn after it, whole. Nothing is
/// ever left out; only a new root makes a request shorter.
///
/// The messages of one request start the next one with the same root unchanged. So a turn's
/// messages come only from its own rows and those of the turn before it.
///
/// The root's text opens the first message. A turn opens with a note when it is the first one
/// sent, when its mode differs from the turn before, when that turn did not complete, or when it
/// carries out a plan.
///
/// No side effects.
///
/// # Errors
///
/// [`ErrorKind::CorruptView`] when the view does not end with the turn of `call` or a
/// stored value is unusable. [`ErrorKind::Agent`] when the request fails validation,
/// with `ContextTooLarge` when it exceeds the bound of any request.
pub fn assemble(call: ModelCallRef, input: &ContextInput<'_>) -> Result<AssembledContext, Error> {
    let current = input.view.turns.last();
    if current.map(|turn| turn.turn.turn_id) != Some(call.turn_id()) {
        return Err(no_current_turn());
    }
    let selection = select::select(input)?;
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
    let selection = select::select(input)?;
    Ok(usage::measure(input, &selection))
}

/// How full the window is with the next request, for deciding what goes before it.
pub(crate) struct Fit {
    pub(crate) usage: ContextUsage,
    /// Whether the messages no reply answers yet fill the space by themselves.
    pub(crate) message_too_large: bool,
    /// Whether nothing but an earlier refusal says that the request is too long.
    pub(crate) only_refused: bool,
}

/// As [`measure`], with what a summary cannot change.
pub(crate) fn fit(input: &ContextInput<'_>) -> Result<Fit, Error> {
    let selection = select::select(input)?;
    let usage = usage::measure(input, &selection);
    let message = usage::unanswered_tokens(&selection, &usage);
    Ok(Fit {
        message_too_large: message >= usage.input_limit,
        only_refused: usage::only_refused(input, &selection, &usage),
        usage,
    })
}

pub(crate) fn no_current_turn() -> Error {
    turn_engine_err!(
        CorruptView { field: "turns" },
        "context view does not end with the current turn"
    )
}

fn byte_count(bytes: usize) -> u64 {
    u64::try_from(bytes).unwrap_or(u64::MAX)
}
