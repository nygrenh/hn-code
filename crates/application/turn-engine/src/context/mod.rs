//! Pure context assembly over a `BranchView` (S3-1 §2.11, S3-3 §5.2).
use crate::prelude::*;

use agent::{
    ChatMessage, ChatRequest, ChatRequestParts, MAX_CHAT_REQUEST_BYTES, ModelCallRef, ProviderCaps,
    ToolDescriptor,
};
use session::BranchView;

use render::{Rendered, message_bytes, render_turn};

pub use parent::ParentEnd;
pub use texts::BlobTexts;
pub(crate) use texts::decode_prefix;

mod parent;
mod render;
mod texts;

/// The default context byte budget.
pub const DEFAULT_CONTEXT_BYTES: u64 = 1024 * 1024;

/// One observed model call: how many input tokens a context of some size cost.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UsageSample {
    /// The assembled context size.
    pub context_bytes: u64,
    /// The input tokens the provider reported.
    pub input_tokens: u64,
}

/// How much context a request may hold: bytes, plus a token limit estimated from usage.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextBudget {
    max_bytes: u64,
    max_input_tokens: Option<u64>,
    sample: Option<UsageSample>,
}

impl ContextBudget {
    /// A budget of `max_bytes`, with no token limit.
    pub const fn new(max_bytes: u64) -> Self {
        Self {
            max_bytes,
            max_input_tokens: None,
            sample: None,
        }
    }

    /// Adds a token limit; it binds once a [`UsageSample`] exists.
    #[must_use]
    pub const fn with_max_input_tokens(mut self, tokens: u64) -> Self {
        self.max_input_tokens = Some(tokens);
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

    /// Returns the bytes selection may use: the byte limit or the token estimate.
    pub fn effective_bytes(&self) -> u64 {
        let (Some(tokens), Some(sample)) = (self.max_input_tokens, self.sample) else {
            return self.max_bytes;
        };
        let estimate =
            u128::from(tokens) * u128::from(sample.context_bytes) / u128::from(sample.input_tokens);
        u64::try_from(estimate).map_or(self.max_bytes, |bytes| bytes.min(self.max_bytes))
    }
}

impl Default for ContextBudget {
    fn default() -> Self {
        Self::new(DEFAULT_CONTEXT_BYTES)
    }
}

/// What one request is assembled from. `view` ends with the turn of `call`.
#[derive(Clone, Copy, Debug)]
pub struct ContextInput<'a> {
    /// The model call; its turn is the current one.
    pub call: ModelCallRef,
    /// The active path, root first.
    pub view: &'a BranchView,
    /// The turn's system prompt.
    pub system: Option<&'a str>,
    /// The tools to offer, already filtered by mode.
    pub tools: &'a [ToolDescriptor],
    /// The provider's capabilities.
    pub caps: ProviderCaps,
    /// The budget.
    pub budget: ContextBudget,
    /// Loaded texts of blob user messages; others render as their preview.
    pub blob_texts: &'a BlobTexts,
    /// How the parent turn ended. `None` reads it from `view`, which may have dropped it.
    pub parent: Option<ParentEnd>,
}

/// An assembled request and what selection did.
#[derive(Clone, Debug)]
pub struct AssembledContext {
    /// The validated request.
    pub request: ChatRequest,
    /// The turns it includes.
    pub turns: u32,
    /// Whether older turns were left out, here or by the view.
    pub trimmed: bool,
}

/// Assembles a request: the current turn always whole, then older turns, newest
/// first, until the next one no longer fits. System prompt and tools count too.
///
/// A failed or interrupted parent adds a note, whose bytes are reserved first. A turn
/// that failed with `ContextTooLarge` is left out with everything before it.
///
/// No side effects.
///
/// # Errors
///
/// [`ErrorKind::CorruptView`] when the view does not end with the current turn or a
/// stored value is unusable. [`ErrorKind::Agent`] when the request fails validation,
/// with `ContextTooLarge` when the current turn alone exceeds the request bound, and
/// `InvalidRequest` when the provider needs reasoning replay that no longer matches.
pub fn assemble(input: ContextInput<'_>) -> Result<AssembledContext, Error> {
    let ContextInput {
        call,
        view,
        system,
        tools,
        caps,
        budget,
        blob_texts,
        parent,
    } = input;
    let (current, older) = view
        .turns
        .split_last()
        .filter(|(last, _)| last.turn.turn_id == call.turn_id())
        .ok_or_else(|| {
            turn_engine_err!(
                CorruptView { field: "turns" },
                "branch view does not end with the current turn"
            )
        })?;
    let tool_bytes: usize = tools
        .iter()
        .map(|tool| {
            tool.name().as_str().len() + tool.description().len() + tool.input_schema().len()
        })
        .sum();
    let base = byte_count(system.map_or(0, str::len).saturating_add(tool_bytes));
    let parent = parent.or_else(|| {
        older
            .last()
            .filter(|turn| current.turn.parent_turn_id == Some(turn.turn.turn_id))
            .map(ParentEnd::of)
    });
    let note = parent
        .and_then(|parent| parent.note(!tools.is_empty()))
        .map(|text| ChatMessage::User { text });
    let mut newest: Vec<ChatMessage> = note.into_iter().collect();
    let overhead = base.saturating_add(rendered_bytes(&newest));
    let bound = byte_count(MAX_CHAT_REQUEST_BYTES);
    let refuse = |kind, text: &str| Error::from_agent(agent::Error::new(kind, text));
    match render_turn(current, caps, blob_texts, bound.saturating_sub(overhead))? {
        Rendered::Messages(messages) => newest.extend(messages),
        Rendered::TooLarge => {
            return Err(refuse(
                agent::ErrorKind::ContextTooLarge,
                "the turn no longer fits in one request; continue in a new turn",
            ));
        }
        Rendered::Unreplayable => {
            return Err(refuse(
                agent::ErrorKind::InvalidRequest,
                "the model needs its exact tool calls replayed, but some were refused or left \
                 out; continue in a new turn",
            ));
        }
    }
    let mut used = base.saturating_add(rendered_bytes(&newest));
    let limit = budget.effective_bytes();
    let mut selected: Vec<Vec<ChatMessage>> = vec![newest];
    let mut trimmed = view.truncated;
    for turn in older.iter().rev() {
        if parent::is_cutoff(turn) {
            trimmed = true;
            break;
        }
        let room = limit.min(bound).saturating_sub(used);
        let Rendered::Messages(messages) = render_turn(turn, caps, blob_texts, room)? else {
            trimmed = true;
            break;
        };
        used = used.saturating_add(rendered_bytes(&messages));
        selected.push(messages);
    }
    let turns = u32::try_from(selected.len()).unwrap_or(u32::MAX);
    let request = ChatRequest::try_new(ChatRequestParts {
        call,
        system: system.map(str::to_owned),
        messages: selected.into_iter().rev().flatten().collect(),
        tools: tools.to_vec(),
    })
    .map_err(Error::from_agent)?;
    Ok(AssembledContext {
        request,
        turns,
        trimmed,
    })
}

fn rendered_bytes(messages: &[ChatMessage]) -> u64 {
    messages
        .iter()
        .map(|message| byte_count(message_bytes(message)))
        .fold(0, u64::saturating_add)
}

fn byte_count(bytes: usize) -> u64 {
    u64::try_from(bytes).unwrap_or(u64::MAX)
}
