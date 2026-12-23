//! Pure context assembly over a `BranchView` (S3-1 §2.11, S3-3 §5.2).
use crate::prelude::*;

use std::collections::BTreeMap;

use agent::{
    ChatMessage, ChatRequest, ChatRequestParts, MAX_CHAT_REQUEST_BYTES, ModelCallRef, ProviderCaps,
    ToolDescriptor,
};
use session::{BranchView, re_exports::TurnId};

use render::{Rendered, message_bytes, render_turn};

pub use parent::{CutOff, ParentEnd};
pub(crate) use render::{MAX_USER_TEXT_BYTES, carries_args, has_args, is_exact};
pub use texts::BlobTexts;
pub(crate) use texts::decode_prefix;

mod notes;
mod parent;
mod render;
mod reply;
mod texts;

/// The default context byte budget.
pub const DEFAULT_CONTEXT_BYTES: u64 = 512 * 1024;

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
    window: Option<u64>,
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
    pub const fn with_window(mut self, tokens: u64) -> Self {
        self.window = Some(tokens);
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
#[derive(Clone, Debug)]
pub struct ContextInput<'a> {
    /// The model call; its turn is the current one.
    pub call: ModelCallRef,
    /// The active path, root first.
    pub view: &'a BranchView,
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
/// Without trimming, the messages of one request start the next one unchanged. So a
/// turn's messages come only from its own rows and those of the turn before it.
///
/// A turn opens with a note when it is the first one sent, when its mode differs from the
/// turn before, or when that turn did not complete. A turn that failed with
/// `ContextTooLarge` is left out with everything before it.
///
/// No side effects.
///
/// # Errors
///
/// [`ErrorKind::CorruptView`] when the view does not end with the current turn or a
/// stored value is unusable. [`ErrorKind::Agent`] when the request fails validation,
/// with `ContextTooLarge` when the current turn alone exceeds the request bound.
pub fn assemble(input: ContextInput<'_>) -> Result<AssembledContext, Error> {
    let ContextInput {
        call,
        view,
        system,
        tools,
        caps,
        budget,
        blob_texts,
        parents,
    } = input;
    if view.turns.last().map(|turn| turn.turn.turn_id) != Some(call.turn_id()) {
        return Err(turn_engine_err!(
            CorruptView { field: "turns" },
            "branch view does not end with the current turn"
        ));
    }
    let tool_bytes: usize = tools
        .iter()
        .map(|tool| {
            tool.name().as_str().len() + tool.description().len() + tool.input_schema().len()
        })
        .sum();
    let mut used = byte_count(system.map_or(0, str::len).saturating_add(tool_bytes));
    let bound = byte_count(MAX_CHAT_REQUEST_BYTES);
    let limit = budget.effective_bytes().min(bound);
    let mut selected: Vec<Vec<ChatMessage>> = Vec::new();
    // The note the oldest selected turn needs once it is the first one sent.
    let mut first_note = None;
    let mut trimmed = view.truncated;
    let mut before = view.turns.as_slice();
    while let Some((turn, older)) = before.split_last() {
        let is_current = selected.is_empty();
        if !is_current && parent::is_cutoff(turn) {
            trimmed = true;
            break;
        }
        let mode = notes::mode_note(turn.turn.mode);
        let changed = older
            .last()
            .is_none_or(|previous| previous.turn.mode != turn.turn.mode);
        let ended = parents.get(&turn.turn.turn_id).cloned().or_else(|| {
            older
                .last()
                .filter(|previous| turn.turn.parent_turn_id == Some(previous.turn.turn_id))
                .map(ParentEnd::of)
        });
        let ended = ended.and_then(|parent| parent.note()).or_else(|| {
            older
                .last()
                .filter(|previous| turn.turn.parent_turn_id == Some(previous.turn.turn_id))
                .and_then(render::cut_note)
        });
        let head = byte_count(
            notes::note_bytes(mode).saturating_add(ended.as_deref().map_or(0, notes::note_bytes)),
        );
        let room = if is_current { bound } else { limit }.checked_sub(used.saturating_add(head));
        let rendered = match room {
            Some(room) => render_turn(turn, caps, blob_texts, room)?,
            None => Rendered::TooLarge,
        };
        let Rendered::Messages(mut messages) = rendered else {
            if is_current {
                return Err(too_large());
            }
            trimmed = true;
            break;
        };
        if let Some(note) = ended {
            notes::open_with(&note, &mut messages);
        }
        if changed {
            notes::open_with(mode, &mut messages);
        }
        first_note = (!changed).then_some(mode);
        used = used.saturating_add(rendered_bytes(&messages));
        selected.push(messages);
        before = older;
    }
    if let (Some(note), Some(first)) = (first_note, selected.last_mut()) {
        notes::open_with(note, first);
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

/// The current turn alone is over the request bound.
pub(crate) fn too_large() -> Error {
    Error::from_agent(agent::Error::new(
        agent::ErrorKind::ContextTooLarge,
        "the turn no longer fits in one request; continue in a new turn",
    ))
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
